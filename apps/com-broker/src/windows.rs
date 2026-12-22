//! Safe WinSafe APIs only. All interfaces are created, invoked and released in this STA.
use gridcraft_vba_bridge::automation::{Backend, Error, OBJECTS, Result};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};
use winsafe::{
    self as w, co,
    prelude::{ole_IMoniker, ole_IPersistFile, ole_IUnknown, oleaut_IDispatch, oleaut_ITypeInfo},
};
#[derive(Default)]
pub struct Windows {
    objects: BTreeMap<u64, w::IDispatch>,
    next: u64,
}
fn hr(e: co::HRESULT) -> Error {
    Error::new(e.raw() as i32, format!("COM HRESULT {e}"))
}
fn failure(e: Box<dyn std::error::Error + Send + Sync>) -> Error {
    let number = if let Some(hr) = e.downcast_ref::<co::HRESULT>() {
        hr.raw() as i32
    } else if let Some(info) = e.downcast_ref::<w::EXCEPINFO>() {
        if info.scode != 0 {
            info.scode
        } else if info.wCode != 0 {
            i32::from(info.wCode)
        } else {
            440
        }
    } else {
        440
    };
    Error::new(number, e.to_string().chars().take(2048).collect::<String>())
}
fn absent(e: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    e.downcast_ref::<co::HRESULT>().is_some_and(|e| matches!(*e, co::HRESULT::DISP_E_MEMBERNOTFOUND | co::HRESULT::DISP_E_UNKNOWNNAME))
}
impl Windows {
    fn object(&self, id: u64) -> Result<&w::IDispatch> {
        self.objects.get(&id).ok_or_else(|| Error::new(91, "COM handle has expired"))
    }
    fn store(&mut self, o: w::IDispatch) -> Result<Json> {
        if o.ptr().is_null() {
            return Ok(json!({"nothing":true}));
        }
        let identity = o.QueryInterface::<w::IUnknown>().map_err(hr)?;
        for (id, old) in &self.objects {
            if old.QueryInterface::<w::IUnknown>().map_err(hr)?.ptr() == identity.ptr() {
                return Ok(json!({"remote":id}));
            }
        }
        if self.objects.len() >= OBJECTS {
            return Err(Error::new(7, "COM object budget exceeded"));
        }
        self.next = self.next.checked_add(1).ok_or_else(|| Error::new(7, "COM handle counter exhausted"))?;
        self.objects.insert(self.next, o);
        Ok(json!({"remote":self.next}))
    }
    fn input(&self, v: &Json) -> Result<w::Variant> {
        Ok(match v {
            Json::Bool(v) => w::Variant::Bool(*v),
            Json::String(s) => w::Variant::Bstr(s.clone()),
            Json::Number(n) => {
                if let Some(n) = n.as_i64() {
                    if let Ok(n) = i32::try_from(n) { w::Variant::I4(n) } else { w::Variant::I8(n) }
                } else {
                    w::Variant::R8(n.as_f64().ok_or_else(|| Error::new(13, "Invalid COM number"))?)
                }
            }
            Json::Object(o) if o.get("empty") == Some(&json!(true)) => w::Variant::Empty,
            Json::Object(o) if o.get("nothing") == Some(&json!(true)) => w::Variant::nothing(),
            Json::Object(o) if o.get("remote").and_then(Json::as_u64).is_some() => {
                w::Variant::Dispatch(self.object(o["remote"].as_u64().ok_or_else(|| Error::new(91, "Invalid COM handle"))?)?.clone())
            }
            _ => return Err(Error::new(13, "Unsupported COM value")),
        })
    }
    fn output(&mut self, v: w::Variant) -> Result<Json> {
        let value = match v {
            w::Variant::Empty => json!({"empty":true}),
            w::Variant::Nothing => json!({"nothing":true}),
            w::Variant::Bool(v) => json!(v),
            w::Variant::Bstr(v) => json!(v),
            w::Variant::I1(v) => json!(v),
            w::Variant::I2(v) => json!(v),
            w::Variant::I4(v) => json!(v),
            w::Variant::I8(v) => json!(v),
            w::Variant::UI1(v) => json!(v),
            w::Variant::UI2(v) => json!(v),
            w::Variant::UI4(v) => json!(v),
            w::Variant::UI8(v) => json!(v),
            w::Variant::R4(v) if v.is_finite() => json!(v),
            w::Variant::R8(v) if v.is_finite() => json!(v),
            w::Variant::Dispatch(v) => return self.store(v),
            w::Variant::Unknown(v) if !v.ptr().is_null() => return self.store(v.QueryInterface::<w::IDispatch>().map_err(hr)?),
            _ => return Err(Error::new(13, "COM result type is outside the supported scalar/object subset")),
        };
        gridcraft_vba_bridge::automation::scalar(&value)?;
        Ok(value)
    }
}
impl Backend for Windows {
    fn platform(&self) -> &str {
        "windows-idispatch"
    }
    fn create(&mut self, progid: &str) -> Result<Json> {
        if self.objects.len() >= OBJECTS {
            return Err(Error::new(7, "COM object budget exceeded"));
        }
        let clsid = w::CLSIDFromProgID(progid).map_err(hr)?;
        let object = w::CoCreateInstance::<w::IDispatch>(&clsid, None::<&w::IUnknown>, co::CLSCTX::SERVER).map_err(hr)?;
        self.store(object)
    }
    fn attach(&mut self, progid: &str) -> Result<Json> {
        if self.objects.len() >= OBJECTS {
            return Err(Error::new(7, "COM object budget exceeded"));
        }
        let clsid = w::CLSIDFromProgID(progid).map_err(hr)?;
        let unknown = w::GetActiveObject(&clsid).map_err(|e| Error::new(429, format!("No running COM object for {progid}: {e}")))?;
        let object = unknown.QueryInterface::<w::IDispatch>().map_err(hr)?;
        self.store(object)
    }
    fn bind(&mut self, path: &str, progid: Option<&str>, allowed: &BTreeSet<String>) -> Result<Json> {
        // Discover the class without activating it. Path authorization was checked
        // in both the document host and the broker before reaching this backend.
        let file_class = w::GetClassFile(path).map_err(hr)?;
        let requested = if let Some(name) = progid {
            w::CLSIDFromProgID(name).map_err(hr)?
        } else {
            let mut approved = false;
            for name in allowed {
                if w::CLSIDFromProgID(name).is_ok_and(|c| c == file_class) {
                    approved = true;
                    break;
                }
            }
            if !approved {
                return Err(Error::new(70, "COM file class is not authorized for this document"));
            }
            file_class
        };
        let object = if requested == file_class {
            let context = w::CreateBindCtx().map_err(hr)?;
            let moniker = w::CreateFileMoniker(path).map_err(hr)?;
            moniker.BindToObject::<w::IDispatch>(&context, None::<&w::IMoniker>).map_err(hr)?
        } else {
            // An explicit alternative class must load the file itself. Never
            // silently substitute an unrelated, newly created empty application.
            let persisted = w::CoCreateInstance::<w::IPersistFile>(&requested, None::<&w::IUnknown>, co::CLSCTX::SERVER).map_err(hr)?;
            persisted.Load(path, co::STGM::READWRITE).map_err(hr)?;
            persisted.QueryInterface::<w::IDispatch>().map_err(hr)?
        };
        self.store(object)
    }
    fn invoke_typed(&mut self, id: u64, member: &str, args: &[Json], value: Option<&Json>, kind: Option<&str>) -> Result<Json> {
        if self.objects.len() >= OBJECTS {
            return Err(Error::new(7, "COM object budget exhausted; release unused references"));
        }
        let object = self.object(id)?.clone();
        let args = args.iter().map(|v| self.input(v)).collect::<Result<Vec<_>>>()?;
        let borrowed = args.iter().collect::<Vec<_>>();
        let result = if let Some(value) = value {
            object.invoke_put_indexed(member, &borrowed, &self.input(value)?, kind == Some("set"))
        } else {
            let default_name = if member.is_empty() {
                object.GetTypeInfo(0, w::LCID::USER_DEFAULT).and_then(|info| info.GetDocumentation(0)).ok().map(|v| v.0).filter(|s| !s.is_empty())
            } else {
                None
            };
            let name = default_name.as_deref().unwrap_or(if member.is_empty() { "Item" } else { member });
            match kind {
                Some("get") => object.invoke_get(name, &borrowed),
                Some("method") => object.invoke_method(name, &borrowed),
                _ => match object.invoke_get(name, &borrowed) {
                    Err(e) if absent(e.as_ref()) => object.invoke_method(name, &borrowed),
                    other => other,
                },
            }
        }
        .map_err(failure)?;
        self.output(result)
    }
    fn invoke(&mut self, id: u64, member: &str, args: &[Json], value: Option<&Json>) -> Result<Json> {
        self.invoke_typed(id, member, args, value, None)
    }

    fn retain(&mut self, ids: &BTreeSet<u64>) {
        self.objects.retain(|id, _| ids.contains(id));
    }
}
