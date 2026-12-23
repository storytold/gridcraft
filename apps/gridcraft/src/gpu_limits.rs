//! The limits asked of a GPU, except on Windows, which switches to OpenGL instead (`graphics`).

use std::sync::Arc;

use eframe::{NativeOptions, egui_wgpu::WgpuSetup, wgpu::Limits};

/// Starts on GPUs below eframe's default limits: a Raspberry Pi 5 passes 15 values between shader
/// stages, not 16 (#4696).
pub fn accept_lower_limits(options: &mut NativeOptions) {
    if let WgpuSetup::CreateNew(create) = &mut options.wgpu_options.wgpu_setup {
        let default_descriptor = Arc::clone(&create.device_descriptor);
        create.device_descriptor = Arc::new(move |adapter| {
            let mut descriptor = default_descriptor(adapter);
            descriptor.required_limits = limits_within(descriptor.required_limits, &adapter.limits());
            descriptor
        });
    }
}

/// `wanted`, with each limit the GPU can't reach set to what it offers.
fn limits_within(wanted: Limits, offered: &Limits) -> Limits {
    wanted.or_worse_values_from(offered)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gpu_is_asked_for_no_more_than_it_offers() {
        let wanted = Limits::default();
        let weaker = Limits { max_inter_stage_shader_variables: 15, max_texture_dimension_2d: 4096, ..Limits::default() };
        assert!(!wanted.check_limits(&weaker));
        assert_eq!(limits_within(wanted.clone(), &weaker), weaker);
        // Nothing more is asked of a better GPU, and an alignment is worse when it is larger.
        let better = Limits { max_inter_stage_shader_variables: 31, min_uniform_buffer_offset_alignment: 64, ..Limits::default() };
        assert_eq!(limits_within(wanted.clone(), &better), wanted);
        let coarser = Limits { min_uniform_buffer_offset_alignment: 512, ..Limits::default() };
        assert_eq!(limits_within(wanted, &coarser), coarser);
    }
}
