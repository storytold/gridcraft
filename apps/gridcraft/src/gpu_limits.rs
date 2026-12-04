//! Preserve full-resolution surfaces on adapters that support textures larger than eframe's default.

use std::sync::Arc;

use eframe::{NativeOptions, egui_wgpu::WgpuSetup, wgpu::Limits};

/// Request the adapter's own texture-side limit, keeping every other requirement unchanged.
/// This also allows an otherwise suitable downlevel adapter to meet the descriptor.
fn surface_texture_limits(mut required: Limits, supported: &Limits) -> Limits {
    required.max_texture_dimension_2d = supported.max_texture_dimension_2d;
    required
}

/// Keep eframe's descriptor and request a larger surface where the selected adapter supports it.
pub fn request_adapter_texture_size(options: &mut NativeOptions) {
    if let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
        let device_descriptor = Arc::clone(&create.device_descriptor);
        create.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = device_descriptor(adapter);
            descriptor.required_limits = surface_texture_limits(descriptor.required_limits, &adapter.limits());
            descriptor
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_texture_size_is_the_adapters_own() {
        for base in [Limits::default(), Limits::downlevel_webgl2_defaults()] {
            let required = Limits { max_texture_dimension_2d: 8192, ..base.clone() };
            for side in [4096, 8192, 16384, 32768] {
                let supported = Limits { max_texture_dimension_2d: side, ..base.clone() };
                let actual = surface_texture_limits(required.clone(), &supported);
                let expected = Limits { max_texture_dimension_2d: side, ..required.clone() };
                assert_eq!(actual, expected);
                assert!(actual.check_limits(&supported));
            }
        }
    }

    #[test]
    fn native_options_keep_creating_their_own_device() {
        let mut options = NativeOptions::default();
        request_adapter_texture_size(&mut options);
        assert!(matches!(options.wgpu_options.wgpu_setup, WgpuSetup::CreateNew(_)));
    }
}
