//! A room as it goes over a transport: the replica's updates sealed with `craft-collab`'s
//! encryption and sent as base64, and presence in `craft-collab`'s awareness encoding with
//! selections in the replica's row and column ids.

use std::sync::Arc;

use gridcraft_collab::awareness::Awareness;
use gridcraft_collab::crypto::{self, Key};
use gridcraft_collab::{CollabError, MAX_UPDATE, Replica, b64_decode, b64_encode, fingerprint};
use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::Workbook;
use serde_json::json;

const ROOM: &str = "mqtt:broker.example:budget";
const UPDATE: &str = "collab/update";
const AWARENESS: &str = "collab/awareness";

/// What a transport carries: the sealed payload as base64 text.
fn seal(key: &Key, method: &str, plain: &[u8]) -> String {
    b64_encode(&crypto::encrypt(key, ROOM, method, plain).expect("encrypt"))
}

fn open(key: &Key, method: &str, wire: &str) -> Result<Vec<u8>, CollabError> {
    crypto::decrypt(key, ROOM, method, &b64_decode(wire)?)
}

struct Peer {
    rep: Replica,
    wb: Arc<Workbook>,
    who: Awareness,
}

impl Peer {
    fn new(id: u64) -> Peer {
        Peer { rep: Replica::new(id), wb: Arc::new(Workbook::new()), who: Awareness::new(id) }
    }

    fn receive(&mut self, key: &Key, wire: &str) -> Result<(), CollabError> {
        let update = open(key, UPDATE, wire)?;
        self.rep.apply_update(&update)?;
        if let Some(r) = self.rep.refresh(&self.wb)? {
            self.wb = Arc::new(r.wb);
        }
        Ok(())
    }

    fn set(&mut self, at: CellRef, v: Value) -> Vec<u8> {
        let mut wb = (*self.wb).clone();
        Arc::make_mut(&mut wb.sheets[0]).set_value(at, v);
        self.wb = Arc::new(wb);
        self.rep.commit(&self.wb, &[]).expect("commit").expect("an update to send")
    }
}

#[test]
fn a_shared_workbook_crosses_the_wire_sealed_and_both_sides_edit_it() {
    let key = Key::generate().expect("key");
    let mut ann = Peer::new(11);
    let mut wb = Workbook::new();
    Arc::make_mut(&mut wb.sheets[0]).set_value(CellRef::new(0, 0), Value::Text("Item".into()));
    Arc::make_mut(&mut wb.sheets[0]).set_value(CellRef::new(1, 1), Value::Number(1.5));
    ann.wb = Arc::new(wb);
    ann.rep.seed(ann.wb.clone(), "Budget").expect("seed");
    let state = ann.rep.full_state();
    assert!(state.len() <= MAX_UPDATE);

    // Ben joins with the room's key and has the same workbook.
    let mut ben = Peer::new(22);
    ben.receive(&key, &seal(&key, UPDATE, &state)).expect("join");
    assert!(ben.rep.is_ready());
    assert_eq!(fingerprint(&ben.wb), fingerprint(&ann.wb));

    // An edit from each side reaches the other.
    let from_ben = ben.set(CellRef::new(2, 0), Value::Text("from Ben".into()));
    ann.receive(&key, &seal(&key, UPDATE, &from_ben)).expect("Ben's edit");
    let from_ann = ann.set(CellRef::new(3, 0), Value::Number(7.0));
    ben.receive(&key, &seal(&key, UPDATE, &from_ann)).expect("Ann's edit");
    assert_eq!(fingerprint(&ben.wb), fingerprint(&ann.wb));
    assert_eq!(ann.wb.sheets[0].cell(CellRef::new(2, 0)).map(|c| c.value.clone()), Some(Value::Text("from Ben".into())));

    // Someone without the key, or a payload replayed as another kind of message, changes nothing.
    let before = fingerprint(&ann.wb);
    let stranger = Key::generate().expect("key");
    let forged = seal(&stranger, UPDATE, &ben.set(CellRef::new(4, 0), Value::Number(1.0)));
    assert_eq!(ann.receive(&key, &forged), Err(CollabError::Decrypt));
    let as_awareness = seal(&key, AWARENESS, &from_ben);
    assert_eq!(ann.receive(&key, &as_awareness), Err(CollabError::Decrypt));
    assert_eq!(fingerprint(&ann.wb), before);
}

#[test]
fn a_peers_selection_arrives_as_presence_and_times_out() {
    let key = Key::generate().expect("key");
    let mut ann = Peer::new(11);
    ann.rep.seed(ann.wb.clone(), "Budget").expect("seed");
    let mut ben = Peer::new(22);
    ben.receive(&key, &seal(&key, UPDATE, &ann.rep.full_state())).expect("join");

    // Ann says who she is and what she has selected, in ids, not addresses.
    let selected = RangeRef::new(CellRef::new(2, 1), CellRef::new(4, 2));
    let selection = ann.rep.selection_to_ids(0, &[selected]).expect("ids");
    let state = json!({"user": {"id": "u1", "name": "Ann", "color": "#3B7DD8"}, "selection": selection});
    let update = ann.who.set_local(Some(state)).expect("a state that fits");
    let wire = seal(&key, AWARENESS, &update);

    assert!(ben.who.apply(&open(&key, AWARENESS, &wire).expect("open"), 0).expect("apply"));
    ben.who.set_local(Some(json!({"user": {"name": "Ben"}}))).expect("a state that fits");
    // Ben draws the others' selections, and lists everyone, himself included.
    let others: Vec<_> = ben.who.peers().collect();
    assert_eq!(others.len(), 1);
    assert_eq!(others[0].1["user"]["name"], "Ann");
    assert_eq!(ben.who.present().count(), 2);
    assert_eq!(ben.rep.selection_from_ids(&others[0].1["selection"]), Some((0, vec![selected])));

    // Ann stops renewing: after the timeout she is gone from Ben's view.
    assert!(ben.who.prune(gridcraft_collab::awareness::TIMEOUT_MS));
    assert_eq!(ben.who.peers().count(), 0);
}
