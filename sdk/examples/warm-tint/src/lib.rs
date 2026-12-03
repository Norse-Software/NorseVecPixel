//! Example filter plugin: moves the colours towards orange.
use nvp_plugin_sdk::{Image, Plugin, export_plugin};

#[derive(Default)]
pub struct WarmTint;

/// The whole filter, apart from the plumbing, so it can be tested on any computer.
pub fn warm(image: &mut Image, amount: f32) {
    let a = amount.clamp(0.0, 1.0);
    image.for_each_pixel(|px| {
        px[0] = (f32::from(px[0]) + 60.0 * a).min(255.0) as u8;
        px[2] = (f32::from(px[2]) * (1.0 - 0.5 * a)) as u8;
    });
}

impl Plugin for WarmTint {
    fn filter(&mut self, _index: usize, image: &mut Image, params: &[f32]) -> Result<(), i32> {
        warm(image, params.first().copied().unwrap_or(0.4));
        Ok(())
    }
}

export_plugin!(WarmTint);

#[cfg(test)]
mod tests {
    use super::*;
    use nvp_plugin_sdk::abi;

    #[test]
    fn warm_moves_red_up_and_blue_down_and_leaves_alpha() {
        let mut px = vec![100u8, 100, 100, 77, 250, 0, 200, 255];
        let mut img = Image {
            width: 2,
            height: 1,
            data: &mut px,
        };
        warm(&mut img, 1.0);
        assert_eq!(px, [160, 100, 50, 77, 255, 0, 100, 255]);
    }

    #[test]
    fn the_exported_filter_reads_its_settings_from_memory() {
        let mut p = WarmTint;
        let mut px = vec![0u8, 0, 200, 255];
        let params = 1.0f32.to_le_bytes();
        let code = abi::call_filter(
            &mut p,
            0,
            px.as_mut_ptr() as usize,
            1,
            1,
            params.as_ptr() as usize,
            1,
        );
        assert_eq!(code, 0);
        assert_eq!(px, [60, 0, 100, 255]);
        // No pixels: an error code.
        assert_ne!(abi::call_filter(&mut p, 0, 0, 1, 1, 0, 0), 0);
    }
}
