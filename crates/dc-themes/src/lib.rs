//! Pure-Rust BetterDiscord / Vencord `.theme.css` and QuickCSS engine for gravecord.
//!
//! Compiles standard `.theme.css` files, `@import` chains, modern CSS Color 4/5 (`oklch`, `oklab`,
//! `color-mix`, `hsl`, `rgb`, `var()`, `calc()`, `@container style(...)`), `@font-face` declarations,
//! background wallpapers/gradients, and the floating-panel geometry of the main window (`layout`) into gravecord's
//! native GPUI theme token table.

pub mod aliases;
pub mod color;
pub mod layout;
pub mod meta;
pub mod parser;

pub use layout::ThemeLayout;
pub use meta::{ThemeMeta, parse_meta};
pub use parser::{
    FontFaceSpec, GradientSpec, ResolvedTheme, ThemeBackground, ThemeDiagnostics,
    compile_stylesheets, extract_css_url, extract_imports, parse_linear_gradient,
};
