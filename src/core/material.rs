//! Window surface material: how much of the desktop shows through the notch.
//!
//! The renderer owns the *look* (body alpha, sheen, rim light); this type is
//! the shared vocabulary between settings, the window layer and the scene so
//! they cannot disagree about what a material means. Backdrop blur itself is
//! applied by DWM through the window layer — the scene only leaves room for it.

use super::geom::Rgba;

/// Surface treatment for the island body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Material {
    /// Opaque fill in the user's notch colour — the original behaviour.
    #[default]
    Solid,
    /// Frosted: DWM's acrylic blur under a tinted shell.
    Acrylic,
    /// Clearer blur with a glassy sheen and rim highlight.
    LiquidGlass,
}

impl Material {
    /// Every material, in picker order.
    pub const ALL: [Material; 3] = [Material::Solid, Material::Acrylic, Material::LiquidGlass];

    /// Stable key stored in `settings.toml`.
    pub fn key(self) -> &'static str {
        match self {
            Material::Solid => "solid",
            Material::Acrylic => "acrylic",
            Material::LiquidGlass => "liquid_glass",
        }
    }

    /// Parse the settings key; unknown values fall back to [`Material::Solid`].
    pub fn from_key(key: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|m| m.key() == key.trim().to_ascii_lowercase())
            .unwrap_or(Material::Solid)
    }

    /// Display name for the settings picker.
    #[allow(dead_code)] // wired by the renderer/settings commits
    pub fn label(self) -> &'static str {
        match self {
            Material::Solid => "Solid",
            Material::Acrylic => "Acrylic",
            Material::LiquidGlass => "Liquid Glass",
        }
    }

    /// One-line picker description.
    #[allow(dead_code)] // wired by the renderer/settings commits
    pub fn description(self) -> &'static str {
        match self {
            Material::Solid => "Opaque fill. Nothing shows through.",
            Material::Acrylic => "Frosted blur with a tinted fill.",
            Material::LiquidGlass => "Clear blur, gloss and rim light.",
        }
    }

    /// Alpha of the painted body. Less than 1 lets the blurred backdrop show.
    pub fn body_alpha(self) -> f32 {
        match self {
            Material::Solid => 1.0,
            Material::Acrylic => 0.42,
            Material::LiquidGlass => 0.16,
        }
    }

    /// Alpha of the DWM backdrop tint, premultiplied into the colour bytes by
    /// [`Material::backdrop_tint`]. Zero means no backdrop at all.
    pub fn backdrop_alpha(self) -> u8 {
        match self {
            Material::Solid => 0,
            Material::Acrylic => 0x80,
            Material::LiquidGlass => 0x26,
        }
    }

    /// Strength of the top-lit sheen gradient painted over the body.
    #[allow(dead_code)] // wired by the renderer/settings commits
    pub fn sheen(self) -> f32 {
        match self {
            Material::Solid => 0.0,
            Material::Acrylic => 0.06,
            Material::LiquidGlass => 0.22,
        }
    }

    /// Strength of the one-pixel rim highlight.
    #[allow(dead_code)] // wired by the renderer/settings commits
    pub fn rim(self) -> f32 {
        match self {
            Material::Solid => 0.0,
            Material::Acrylic => 0.08,
            Material::LiquidGlass => 0.26,
        }
    }

    /// Tint handed to DWM's acrylic policy as `0xAABBGGRR`, carrying the
    /// user's notch colour at this material's backdrop alpha. `0` for Solid.
    pub fn backdrop_tint(self, color: Rgba) -> u32 {
        let a = self.backdrop_alpha();
        if a == 0 {
            return 0;
        }
        let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        (a as u32) << 24
            | channel(color.b) << 16
            | channel(color.g) << 8
            | channel(color.r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip_and_unknown_falls_back() {
        for m in Material::ALL {
            assert_eq!(Material::from_key(m.key()), m);
        }
        assert_eq!(Material::from_key("LIQUID_GLASS"), Material::LiquidGlass);
        assert_eq!(Material::from_key("nope"), Material::Solid);
        assert_eq!(Material::from_key(""), Material::Solid);
    }

    #[test]
    fn solid_is_fully_opaque_and_has_no_backdrop() {
        let c = Rgba::parse_hex("#1e1c1c").unwrap();
        assert_eq!(Material::Solid.body_alpha(), 1.0);
        assert_eq!(Material::Solid.backdrop_tint(c), 0);
        assert_eq!(Material::Solid.sheen(), 0.0);
        assert_eq!(Material::Solid.rim(), 0.0);
    }

    #[test]
    fn translucent_materials_leave_room_for_the_backdrop() {
        for m in [Material::Acrylic, Material::LiquidGlass] {
            assert!(m.body_alpha() < 1.0, "{m:?} must let the backdrop through");
            assert!(m.backdrop_alpha() > 0, "{m:?} must ask DWM for a blur");
            assert!(m.sheen() > 0.0 && m.rim() > 0.0);
        }
        assert!(Material::LiquidGlass.body_alpha() < Material::Acrylic.body_alpha());
    }

    #[test]
    fn tint_is_abgr_in_the_notch_colour() {
        let c = Rgba::rgba(0x12 as f32 / 255.0, 0x34 as f32 / 255.0, 0x56 as f32 / 255.0, 1.0);
        let tint = Material::Acrylic.backdrop_tint(c);
        assert_eq!(tint >> 24, Material::Acrylic.backdrop_alpha() as u32);
        assert_eq!((tint >> 16) & 0xff, 0x56, "red channel lives in the low byte");
        assert_eq!((tint >> 8) & 0xff, 0x34);
        assert_eq!(tint & 0xff, 0x12);
    }
}
