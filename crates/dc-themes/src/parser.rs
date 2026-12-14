//! Pure-Rust CSS stylesheet parser & evaluator built on `cssparser 0.37`.
//! Extracts `@import` links, `@font-face` rules, custom properties (`--*`) across `:root` / `body` /
//! `.theme-*` / `@media` / `@container style(...)`, fonts, backgrounds, gradients, and diagnostics.

use crate::aliases::expand_aliases;
use crate::color::{eval_numeric, parse_color, split_top_level};
use crate::layout::{
    PANEL_PROPS, Panel, ThemeLayout, derive_layout, discord_length_default, expand_box_shorthand,
    panel_of_class,
};
use cssparser::{Parser, ParserInput, Token};
use dc_tokens::Theme;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// A single parsed `@font-face` entry (e.g. from Google Fonts CSS or inline `@font-face`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FontFaceSpec {
    pub family: String,
    pub url: String,
    pub weight: u16,
    pub italic: bool,
}

/// A parsed `linear-gradient(...)` stop `(packed_0xRRGGBBAA, position_0_to_1)`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GradientSpec {
    pub angle_deg: f32,
    pub stops: Vec<(u32, f32)>,
}

/// Extracted window background (ClearVision / FrostedGlass / Translucence / gradient themes).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ThemeBackground {
    /// Remote or `file://` image URL from `--background-image` or `body`/`#app-mount` `background-image`.
    pub image_url: Option<String>,
    /// Linear gradient fallback / backdrop from `background-image: linear-gradient(...)`.
    pub gradient: Option<GradientSpec>,
    /// Optional blur radius in logical pixels (`--background-blur`).
    pub blur_px: f32,
    /// Optional tint/shading overlay color (`0xRRGGBBAA`, e.g. `--background-shading` or `--backdrop-overlay`).
    pub shading: Option<u32>,
    /// Optional overall wallpaper opacity (`0.0..=1.0`, default `1.0`).
    pub opacity: f32,
}

impl ThemeBackground {
    pub fn is_active(&self) -> bool {
        self.image_url.is_some() || self.gradient.is_some()
    }
}

/// Transparent compatibility summary shown in Settings -> Themes.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeDiagnostics {
    pub total_rules: usize,
    pub matched_rules: usize,
    pub unsupported_rules: usize,
    pub resolved_tokens: usize,
    pub custom_vars_count: usize,
    pub font_faces_count: usize,
    pub import_urls: Vec<String>,
    /// Sample of selector/rule patterns that target Chromium DOM layout rather than tokens.
    pub unsupported_samples: Vec<String>,
}

/// Fully compiled theme state ready for `ui::color`, font loader, and backdrop rendering.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ResolvedTheme {
    /// Overridden Discord design tokens (`--token-name` -> packed `0xRRGGBBAA`).
    pub tokens: HashMap<String, u32>,
    /// All resolved raw custom property strings (`--*` -> expanded value).
    pub vars: HashMap<String, String>,
    /// Optional UI font family (`--font-primary` / `--font` / `body { font-family }`).
    pub ui_font: Option<String>,
    /// Optional monospace font family (`--font-code` / `--code-font`).
    pub code_font: Option<String>,
    /// Parsed `@font-face` declarations discovered in the stylesheet(s).
    pub font_faces: Vec<FontFaceSpec>,
    /// Window wallpaper / gradient / blur / shading configuration.
    pub background: ThemeBackground,
    /// Floating-panel geometry, when the theme spaces the main window's panels apart.
    pub layout: Option<ThemeLayout>,
    /// Diagnostic counts & warnings for the user.
    pub diagnostics: ThemeDiagnostics,
}

#[derive(Clone, Debug)]
struct RawDecl {
    name: String,
    value: String,
    important: bool,
    specificity: u16,
    order: usize,
}

/// A box property declared on one of the main window's panels (`layout::Panel`).
#[derive(Clone, Debug)]
struct PanelDecl {
    panel: Panel,
    decl: RawDecl,
}

#[derive(Clone, Debug)]
struct ContainerBlock {
    cond: ContainerCond,
    decls: Vec<RawDecl>,
    bg_decls: Vec<RawDecl>,
    font_decls: Vec<RawDecl>,
    panel_decls: Vec<PanelDecl>,
}

#[derive(Clone, Debug)]
struct ContainerCond {
    negated: bool,
    var_name: String,
    expected: String,
}

#[derive(Default)]
struct CollectState {
    imports: Vec<String>,
    font_faces: Vec<FontFaceSpec>,
    var_decls: Vec<RawDecl>,
    bg_decls: Vec<RawDecl>,
    font_decls: Vec<RawDecl>,
    panel_decls: Vec<PanelDecl>,
    containers: Vec<ContainerBlock>,
    total_rules: usize,
    matched_rules: usize,
    unsupported_rules: usize,
    unsupported_samples: Vec<String>,
    order_seq: usize,
}

/// Extracts all `@import` URLs in source order from a CSS stylesheet.
pub fn extract_imports(css: &str) -> Vec<String> {
    let mut state = CollectState::default();
    parse_sheet(css, Theme::Darker, &mut state, true);
    state.imports
}

/// Compiles one or more CSS stylesheets (in cascade order: imported base first, then theme, then QuickCSS)
/// against `base_theme` (`Dark`, `Light`, `Darker`, `Midnight`).
pub fn compile_stylesheets(sources: &[&str], base_theme: Theme) -> ResolvedTheme {
    let mut state = CollectState::default();
    for css in sources {
        parse_sheet(css, base_theme, &mut state, false);
    }

    // Pass 1: resolve unconditional custom properties (`--*`) so `@container style(--colors: on)` can be tested.
    let mut raw_vars = apply_decl_cascade(&state.var_decls);
    let mut resolved_vars = resolve_all_vars(&raw_vars, base_theme);

    // Pass 2: evaluate `@container style(...)` blocks against Pass 1 variables and re-cascade matching blocks!
    let mut extra_vars = state.var_decls.clone();
    let mut extra_bg = state.bg_decls.clone();
    let mut extra_font = state.font_decls.clone();
    let mut extra_panel = state.panel_decls.clone();
    let mut activated_any = false;
    for block in &state.containers {
        if eval_container_cond(&block.cond, &resolved_vars) {
            activated_any = true;
            extra_vars.extend(block.decls.iter().cloned());
            extra_bg.extend(block.bg_decls.iter().cloned());
            extra_font.extend(block.font_decls.iter().cloned());
            extra_panel.extend(block.panel_decls.iter().cloned());
        }
    }
    if activated_any {
        raw_vars = apply_decl_cascade(&extra_vars);
        resolved_vars = resolve_all_vars(&raw_vars, base_theme);
    }

    // Parse every resolved custom property that evaluates to a CSS color into our token table.
    let mut tokens = HashMap::new();
    for (name, value) in &resolved_vars {
        if let Some(color) = parse_color(value) {
            tokens.insert(name.clone(), color);
        } else if let Some(rgb_color) = parse_bare_rgb_triplet(value) {
            // Many Discord/Vencord themes define `--brand-experiment: 88, 101, 242;`
            if is_color_like_var(name) {
                tokens.insert(name.clone(), rgb_color);
            }
        }
    }

    // Apply bidirectional Legacy BetterDiscord <-> Visual Refresh token aliases without clobbering explicit tokens.
    expand_aliases(&mut tokens);

    // Resolve UI & code fonts (custom vars take precedence, then `body { font-family }`).
    let font_props = apply_decl_cascade(&extra_font);
    let ui_font = extract_ui_font(&resolved_vars, &font_props);
    let code_font = extract_code_font(&resolved_vars);

    // Resolve background image / gradient / blur / shading.
    let background = extract_background(&resolved_vars, &extra_bg);

    // Floating-panel geometry from the rules aimed at the main window's panels.
    let layout = derive_layout(
        &panel_props(&extra_panel, &resolved_vars, base_theme),
        crate::layout::ThemeShell::from_vars(&resolved_vars),
    );

    let custom_vars_count = resolved_vars.len();
    let resolved_tokens = tokens.len();
    let font_faces_count = state.font_faces.len();

    ResolvedTheme {
        tokens,
        vars: resolved_vars,
        ui_font,
        code_font,
        font_faces: state.font_faces,
        background,
        layout,
        diagnostics: ThemeDiagnostics {
            total_rules: state.total_rules,
            matched_rules: state.matched_rules,
            unsupported_rules: state.unsupported_rules,
            resolved_tokens,
            custom_vars_count,
            font_faces_count,
            import_urls: state.imports,
            unsupported_samples: state.unsupported_samples,
        },
    }
}

fn parse_sheet(css: &str, base_theme: Theme, state: &mut CollectState, imports_only: bool) {
    let mut input = ParserInput::new(css);
    let mut parser = Parser::new(&mut input);
    parse_rule_list(&mut parser, base_theme, state, imports_only, None);
}

fn parse_rule_list(
    parser: &mut Parser<'_, '_>,
    base_theme: Theme,
    state: &mut CollectState,
    imports_only: bool,
    active_container: Option<&mut ContainerBlock>,
) {
    let mut active_container = active_container;
    while !parser.is_exhausted() {
        let start = parser.position();
        let Ok(tok) = parser.next().cloned() else {
            break;
        };
        match tok {
            Token::AtKeyword(ref kw) => {
                let kw_lower = kw.to_ascii_lowercase();
                parse_at_rule(
                    parser,
                    &kw_lower,
                    base_theme,
                    state,
                    imports_only,
                );
            }
            Token::Semicolon => {}
            _ => {
                // Qualified rule: read prelude up to '{' or ';'
                let prelude_start = start;
                skip_nested_if_needed(parser, &tok);
                let mut hit_block = false;
                let mut prelude_end = parser.position();
                while !parser.is_exhausted() {
                    let pos_before = parser.position();
                    match parser.next().cloned() {
                        Ok(Token::CurlyBracketBlock) => {
                            prelude_end = pos_before;
                            hit_block = true;
                            break;
                        }
                        Ok(Token::Semicolon) => {
                            break;
                        }
                        Ok(other) => {
                            skip_nested_if_needed(parser, &other);
                        }
                        Err(_) => break,
                    }
                }
                if !hit_block {
                    continue;
                }
                let selector = parser.slice(prelude_start..prelude_end).trim().to_owned();
                if imports_only {
                    let _ = parser.parse_nested_block(|nested| {
                        skip_block(nested);
                        Ok::<_, cssparser::ParseError<'_, ()>>(())
                    });
                    continue;
                }
                state.total_rules += 1;
                let scope = match_selector_scope(&selector, base_theme);
                let panels = if scope.is_none() {
                    match_panel_selectors(&selector, base_theme)
                } else {
                    Vec::new()
                };
                let _ = parser.parse_nested_block(|nested| {
                    if let Some(scope) = scope {
                        state.matched_rules += 1;
                        let decls = parse_declaration_block(nested);
                        for (name, value, important) in decls {
                            state.order_seq += 1;
                            let order = state.order_seq;
                            if name.starts_with("--") {
                                let d = RawDecl {
                                    name,
                                    value,
                                    important,
                                    specificity: scope.specificity,
                                    order,
                                };
                                if let Some(ref mut cb) = active_container {
                                    cb.decls.push(d);
                                } else {
                                    state.var_decls.push(d);
                                }
                            } else if scope.allow_bg
                                && matches!(name.as_str(), "background" | "background-image")
                            {
                                let d = RawDecl {
                                    name,
                                    value,
                                    important,
                                    specificity: scope.specificity,
                                    order,
                                };
                                if let Some(ref mut cb) = active_container {
                                    cb.bg_decls.push(d);
                                } else {
                                    state.bg_decls.push(d);
                                }
                            } else if scope.allow_font && name == "font-family" {
                                let d = RawDecl {
                                    name,
                                    value,
                                    important,
                                    specificity: scope.specificity,
                                    order,
                                };
                                if let Some(ref mut cb) = active_container {
                                    cb.font_decls.push(d);
                                } else {
                                    state.font_decls.push(d);
                                }
                            }
                        }
                    } else if !panels.is_empty() {
                        state.matched_rules += 1;
                        for (name, value, important) in parse_declaration_block(nested) {
                            if !PANEL_PROPS.contains(&name.as_str()) {
                                continue;
                            }
                            for (longhand, side) in expand_box_shorthand(&name, &value) {
                                for &(panel, specificity) in &panels {
                                    state.order_seq += 1;
                                    let d = PanelDecl {
                                        panel,
                                        decl: RawDecl {
                                            name: longhand.clone(),
                                            value: side.clone(),
                                            important,
                                            specificity,
                                            order: state.order_seq,
                                        },
                                    };
                                    if let Some(ref mut cb) = active_container {
                                        cb.panel_decls.push(d);
                                    } else {
                                        state.panel_decls.push(d);
                                    }
                                }
                            }
                        }
                    } else {
                        state.unsupported_rules += 1;
                        if state.unsupported_samples.len() < 12 && !selector.is_empty() {
                            let compact = selector.split_whitespace().collect::<Vec<_>>().join(" ");
                            let clipped = if compact.len() > 72 {
                                format!("{}...", &compact[..69])
                            } else {
                                compact
                            };
                            if !state.unsupported_samples.contains(&clipped) {
                                state.unsupported_samples.push(clipped);
                            }
                        }
                        skip_block(nested);
                    }
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
            }
        }
    }
}

fn parse_at_rule(
    parser: &mut Parser<'_, '_>,
    kw_lower: &str,
    base_theme: Theme,
    state: &mut CollectState,
    imports_only: bool,
) {
    let prelude_start = parser.position();
    let mut prelude_end = prelude_start;
    let mut has_block = false;
    while !parser.is_exhausted() {
        let pos_before = parser.position();
        match parser.next().cloned() {
            Ok(Token::Semicolon) => {
                prelude_end = pos_before;
                break;
            }
            Ok(Token::CurlyBracketBlock) => {
                prelude_end = pos_before;
                has_block = true;
                break;
            }
            Ok(other) => {
                skip_nested_if_needed(parser, &other);
                prelude_end = parser.position();
            }
            Err(_) => break,
        }
    }
    let prelude = parser.slice(prelude_start..prelude_end).trim().to_owned();

    match kw_lower {
        "import" => {
            if let Some(url) = extract_css_url(&prelude) {
                state.imports.push(url);
            }
            if has_block {
                let _ = parser.parse_nested_block(|nested| {
                    skip_block(nested);
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
            }
        }
        "font-face" if has_block && !imports_only => {
            let _ = parser.parse_nested_block(|nested| {
                let decls = parse_declaration_block(nested);
                if let Some(spec) = build_font_face(&decls) {
                    state.font_faces.push(spec);
                }
                Ok::<_, cssparser::ParseError<'_, ()>>(())
            });
        }
        // `@property --x { initial-value: v }`: the value a toggle has when no rule sets it, below every rule.
        "property" if has_block && !imports_only => {
            let name = prelude.trim().to_owned();
            let _ = parser.parse_nested_block(|nested| {
                for (prop, value, _) in parse_declaration_block(nested) {
                    if prop == "initial-value" && name.starts_with("--") {
                        state.var_decls.push(RawDecl {
                            name: name.clone(),
                            value,
                            important: false,
                            specificity: 0,
                            order: 0,
                        });
                    }
                }
                Ok::<_, cssparser::ParseError<'_, ()>>(())
            });
        }
        "media" if has_block => {
            let matches_media = imports_only || media_matches(&prelude, base_theme);
            let _ = parser.parse_nested_block(|nested| {
                if matches_media {
                    parse_rule_list(nested, base_theme, state, imports_only, None);
                } else {
                    skip_block(nested);
                }
                Ok::<_, cssparser::ParseError<'_, ()>>(())
            });
        }
        "supports" | "layer" if has_block => {
            let _ = parser.parse_nested_block(|nested| {
                parse_rule_list(nested, base_theme, state, imports_only, None);
                Ok::<_, cssparser::ParseError<'_, ()>>(())
            });
        }
        "container" if has_block && !imports_only => {
            if let Some(cond) = parse_container_style_cond(&prelude) {
                let mut block = ContainerBlock {
                    cond,
                    decls: Vec::new(),
                    bg_decls: Vec::new(),
                    font_decls: Vec::new(),
                    panel_decls: Vec::new(),
                };
                let _ = parser.parse_nested_block(|nested| {
                    parse_rule_list(nested, base_theme, state, false, Some(&mut block));
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
                state.containers.push(block);
            } else {
                let _ = parser.parse_nested_block(|nested| {
                    skip_block(nested);
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
            }
        }
        _ => {
            if has_block {
                let _ = parser.parse_nested_block(|nested| {
                    skip_block(nested);
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
            }
        }
    }
}

fn skip_nested_if_needed(parser: &mut Parser<'_, '_>, tok: &Token<'_>) {
    if matches!(
        tok,
        Token::Function(_)
            | Token::ParenthesisBlock
            | Token::SquareBracketBlock
            | Token::CurlyBracketBlock
    ) {
        let _ = parser.parse_nested_block(|nested| {
            skip_block(nested);
            Ok::<_, cssparser::ParseError<'_, ()>>(())
        });
    }
}

fn skip_block(parser: &mut Parser<'_, '_>) {
    while let Ok(tok) = parser.next().cloned() {
        skip_nested_if_needed(parser, &tok);
    }
}

/// Parses `prop: value [!important];` declarations inside a `{ ... }` block.
/// Also handles nested blocks (CSS Nesting inside `:root` or `.theme-dark { ... }`) gracefully.
fn parse_declaration_block(parser: &mut Parser<'_, '_>) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    while !parser.is_exhausted() {
        let Ok(tok) = parser.next().cloned() else {
            break;
        };
        match tok {
            Token::Ident(ref name) => {
                let prop_name = name.to_string();
                // Expect ':'
                match parser.next() {
                    Ok(Token::Colon) => {}
                    Ok(Token::CurlyBracketBlock) => {
                        let _ = parser.parse_nested_block(|nested| {
                            skip_block(nested);
                            Ok::<_, cssparser::ParseError<'_, ()>>(())
                        });
                        continue;
                    }
                    Ok(Token::Semicolon) | Err(_) => continue,
                    Ok(_) => {
                        skip_until_semi_or_block(parser);
                        continue;
                    }
                }
                let val_start = parser.position();
                let mut val_end = val_start;
                let mut nested_block = false;
                while !parser.is_exhausted() {
                    let pos_before = parser.position();
                    match parser.next().cloned() {
                        Ok(Token::Semicolon) => {
                            val_end = pos_before;
                            break;
                        }
                        Ok(Token::CurlyBracketBlock) => {
                            nested_block = true;
                            let _ = parser.parse_nested_block(|nested| {
                                skip_block(nested);
                                Ok::<_, cssparser::ParseError<'_, ()>>(())
                            });
                            break;
                        }
                        Ok(other) => {
                            skip_nested_if_needed(parser, &other);
                            val_end = parser.position();
                        }
                        Err(_) => break,
                    }
                }
                if nested_block {
                    continue;
                }
                let raw_val = parser.slice(val_start..val_end).trim();
                let (clean_val, important) = strip_important(raw_val);
                if !clean_val.is_empty() {
                    let norm_name = if prop_name.starts_with("--") {
                        prop_name
                    } else {
                        prop_name.to_ascii_lowercase()
                    };
                    out.push((norm_name, clean_val.to_owned(), important));
                }
            }
            Token::CurlyBracketBlock => {
                let _ = parser.parse_nested_block(|nested| {
                    skip_block(nested);
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
            }
            Token::Semicolon => {}
            _ => {
                skip_until_semi_or_block(parser);
            }
        }
    }
    out
}

fn skip_until_semi_or_block(parser: &mut Parser<'_, '_>) {
    while let Ok(tok) = parser.next().cloned() {
        match tok {
            Token::Semicolon => break,
            Token::CurlyBracketBlock => {
                let _ = parser.parse_nested_block(|nested| {
                    skip_block(nested);
                    Ok::<_, cssparser::ParseError<'_, ()>>(())
                });
                break;
            }
            other => skip_nested_if_needed(parser, &other),
        }
    }
}

fn strip_important(s: &str) -> (&str, bool) {
    let trimmed = s.trim();
    if let Some(idx) = trimmed.rfind('!')
        && trimmed[idx + 1..].trim().eq_ignore_ascii_case("important")
    {
        return (trimmed[..idx].trim(), true);
    }
    (trimmed, false)
}

#[derive(Clone, Copy)]
struct ScopeMatch {
    specificity: u16,
    allow_bg: bool,
    allow_font: bool,
}

fn strip_css_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        if let Some(end) = after.find("*/") {
            rest = &after[end + 2..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

/// Evaluates whether a CSS selector list applies to Gravecord's global root/theme scope.
fn match_selector_scope(selector_list: &str, base_theme: Theme) -> Option<ScopeMatch> {
    let cleaned = strip_css_comments(selector_list);
    let mut best: Option<ScopeMatch> = None;
    for raw_sel in split_top_level(&cleaned, ',') {
        if let Some(m) = match_single_selector(raw_sel.trim(), base_theme) {
            best = Some(match best {
                Some(prev) => ScopeMatch {
                    specificity: prev.specificity.max(m.specificity),
                    allow_bg: prev.allow_bg || m.allow_bg,
                    allow_font: prev.allow_font || m.allow_font,
                },
                None => m,
            });
        }
    }
    best
}

/// The main-window panels a selector list styles (`layout::Panel`), each with its specificity: a selector counts when
/// its last compound is exactly one panel class and everything before it is a root scope (`#app-mount`, `body`,
/// `.theme-dark`, ...). A pseudo-class, a second class or a sibling combinator on the panel leaves it out.
fn match_panel_selectors(selector_list: &str, base_theme: Theme) -> Vec<(Panel, u16)> {
    let cleaned = strip_css_comments(selector_list);
    let mut out: Vec<(Panel, u16)> = Vec::new();
    for raw_sel in split_top_level(&cleaned, ',') {
        let segments: Vec<&str> = raw_sel
            .split(|c: char| c.is_ascii_whitespace() || c == '>')
            .filter(|s| !s.is_empty())
            .collect();
        let Some((last, scopes)) = segments.split_last() else {
            continue;
        };
        let Some(panel) = last.strip_prefix('.').and_then(panel_of_class) else {
            continue;
        };
        let mut specificity: u16 = 10;
        let mut scoped = true;
        for seg in scopes {
            match match_single_selector(seg, base_theme) {
                Some(m) => specificity = specificity.saturating_add(m.specificity),
                None => {
                    scoped = false;
                    break;
                }
            }
        }
        if !scoped {
            continue;
        }
        match out.iter_mut().find(|(p, _)| *p == panel) {
            Some(entry) => entry.1 = entry.1.max(specificity),
            None => out.push((panel, specificity)),
        }
    }
    out
}

fn match_single_selector(sel: &str, base_theme: Theme) -> Option<ScopeMatch> {
    if sel.is_empty() {
        return None;
    }
    let is_light = base_theme == Theme::Light;
    let is_dark_family = !is_light;

    // Strip `:where(...)` / `:is(...)` wrapper when single-level (but keep `:not(...)` intact for compound check!)
    let normalized = sel.replace(":where(", " ").replace(":is(", " ");

    // Reject selectors targeting specific inner Discord components (those are structural DOM rules, not root tokens)
    let segments: Vec<&str> = normalized
        .split(|c: char| c.is_ascii_whitespace() || c == '>' || c == '+' || c == '~')
        .filter(|s| !s.is_empty() && *s != ")")
        .collect();
    if segments.is_empty() {
        return None;
    }

    let mut specificity: u16 = 0;
    let mut allow_bg = false;
    let mut allow_font = false;
    let mut saw_root_or_theme = false;

    for seg in segments {
        let mut s = seg.to_ascii_lowercase();
        while s.ends_with(')') && s.matches(')').count() > s.matches('(').count() {
            s.pop();
        }
        // Split compound selector like `body.theme-dark:not(.custom-user-profile-theme)` into pieces
        let mut cursor = s.as_str();
        while !cursor.is_empty() {
            if let Some(rest) = cursor.strip_prefix(":not(") {
                let close = rest.find(')').unwrap_or(rest.len());
                let arg = rest[..close].trim();
                if arg == ".theme-light" && is_light {
                    return None;
                }
                if arg == ".theme-dark" && is_dark_family {
                    return None;
                }
                // `.theme-dark:not(.custom-user-profile-theme)` matches the main app!
                cursor = rest.get(close + 1..).unwrap_or("");
                continue;
            }
            if let Some(rest) = cursor.strip_prefix(":root") {
                saw_root_or_theme = true;
                specificity = specificity.saturating_add(10);
                cursor = rest;
                continue;
            }
            if let Some(rest) = cursor.strip_prefix("html") {
                saw_root_or_theme = true;
                specificity = specificity.saturating_add(1);
                cursor = rest;
                continue;
            }
            if let Some(rest) = cursor.strip_prefix("body") {
                saw_root_or_theme = true;
                allow_bg = true;
                allow_font = true;
                specificity = specificity.saturating_add(2);
                cursor = rest;
                continue;
            }
            if let Some(rest) = cursor.strip_prefix('*') {
                saw_root_or_theme = true;
                cursor = rest;
                continue;
            }
            if let Some(rest) = cursor.strip_prefix("#app-mount") {
                saw_root_or_theme = true;
                allow_bg = true;
                specificity = specificity.saturating_add(100);
                cursor = rest;
                continue;
            }
            if cursor.starts_with('.') {
                let end = cursor[1..]
                    .find(['.', '#', ':', '['])
                    .map_or(cursor.len(), |i| i + 1);
                let cls = &cursor[1..end];
                cursor = &cursor[end..];
                match cls {
                    "theme-dark" => {
                        if !is_dark_family {
                            return None;
                        }
                        saw_root_or_theme = true;
                        specificity = specificity.saturating_add(20);
                    }
                    "theme-darker" => {
                        if base_theme != Theme::Darker {
                            return None;
                        }
                        saw_root_or_theme = true;
                        specificity = specificity.saturating_add(25);
                    }
                    "theme-midnight" | "theme-amoled" | "theme-onyx" => {
                        if base_theme != Theme::Midnight {
                            return None;
                        }
                        saw_root_or_theme = true;
                        specificity = specificity.saturating_add(25);
                    }
                    "theme-light" => {
                        if !is_light {
                            return None;
                        }
                        saw_root_or_theme = true;
                        specificity = specificity.saturating_add(20);
                    }
                    "visual-refresh" | "custom-theme-background" | "app-focused" | "full-motion"
                    | "platform-win" | "platform-osx" | "platform-linux" | "density-default"
                    | "density-cozy" | "density-compact" => {
                        saw_root_or_theme = true;
                        specificity = specificity.saturating_add(12);
                    }
                    c if c.starts_with("appmount_")
                        || c.starts_with("bg_")
                        || c.starts_with("app_")
                        || c == "app" =>
                    {
                        saw_root_or_theme = true;
                        allow_bg = true;
                        specificity = specificity.saturating_add(15);
                    }
                    _ => return None,
                }
                continue;
            }
            if cursor.starts_with('[') {
                let end = cursor.find(']').map_or(cursor.len(), |i| i + 1);
                let attr = &cursor[..end];
                cursor = &cursor[end..];
                if attr.contains("appmount")
                    || attr.contains("class*=\"bg_\"")
                    || attr.contains("class*='bg_'")
                    || attr.contains("class*=\"app_\"")
                    || attr.contains("class*='app_'")
                {
                    saw_root_or_theme = true;
                    allow_bg = true;
                    specificity = specificity.saturating_add(15);
                } else if attr.contains("theme-dark") {
                    if !is_dark_family {
                        return None;
                    }
                    saw_root_or_theme = true;
                    specificity = specificity.saturating_add(20);
                } else if attr.contains("theme-light") {
                    if !is_light {
                        return None;
                    }
                    saw_root_or_theme = true;
                    specificity = specificity.saturating_add(20);
                } else if attr.contains("lang") || attr.contains("data-") {
                    saw_root_or_theme = true;
                    specificity = specificity.saturating_add(5);
                } else {
                    return None;
                }
                continue;
            }
            if cursor.starts_with(':') {
                // Unknown pseudo-class like `:hover` or `::before` -> not a root token scope
                return None;
            }
            return None;
        }
    }

    saw_root_or_theme.then_some(ScopeMatch {
        specificity,
        allow_bg,
        allow_font,
    })
}

fn media_matches(prelude: &str, base_theme: Theme) -> bool {
    let lower = prelude.to_ascii_lowercase();
    if lower.contains("print") && !lower.contains("screen") {
        return false;
    }
    if lower.contains("prefers-color-scheme") {
        if lower.contains("light") {
            return base_theme == Theme::Light;
        }
        if lower.contains("dark") {
            return base_theme != Theme::Light;
        }
    }
    true
}

/// Parses `@container style(--colors: on)` or `@container not style(--colors: off)`.
fn parse_container_style_cond(prelude: &str) -> Option<ContainerCond> {
    let trimmed = prelude.trim();
    let lower = trimmed.to_ascii_lowercase();
    let idx = lower.find("style(")?;
    let negated = lower[..idx].contains("not");
    let after = &trimmed[idx + "style(".len()..];
    let close = after.find(')')?;
    let inside = after[..close].trim();
    let (var_part, val_part) = inside.split_once(':')?;
    let var_name = var_part.trim();
    if !var_name.starts_with("--") {
        return None;
    }
    Some(ContainerCond {
        negated,
        var_name: var_name.to_owned(),
        expected: val_part.trim().to_owned(),
    })
}

fn eval_container_cond(cond: &ContainerCond, vars: &HashMap<String, String>) -> bool {
    let actual = vars.get(&cond.var_name).map(|s| s.trim()).unwrap_or("");
    let matched = actual.eq_ignore_ascii_case(cond.expected.trim());
    if cond.negated { !matched } else { matched }
}

fn apply_decl_cascade(decls: &[RawDecl]) -> HashMap<String, String> {
    let mut best: HashMap<&str, &RawDecl> = HashMap::new();
    for d in decls {
        let replace = match best.get(d.name.as_str()) {
            None => true,
            Some(prev) => {
                (d.important, d.specificity, d.order) >= (prev.important, prev.specificity, prev.order)
            }
        };
        if replace {
            best.insert(d.name.as_str(), d);
        }
    }
    best.into_iter()
        .map(|(k, v)| (k.to_owned(), v.value.clone()))
        .collect()
}

fn resolve_all_vars(raw: &HashMap<String, String>, base_theme: Theme) -> HashMap<String, String> {
    let mut resolved = HashMap::with_capacity(raw.len());
    for key in raw.keys() {
        let mut visiting = HashSet::new();
        let val = resolve_var_key(key, raw, &mut resolved, &mut visiting, base_theme);
        resolved.insert(key.clone(), val);
    }
    resolved
}

/// Each panel's winning box properties, `var()` expanded against the theme's variables.
fn panel_props(
    decls: &[PanelDecl],
    vars: &HashMap<String, String>,
    base_theme: Theme,
) -> HashMap<(Panel, String), String> {
    let mut best: HashMap<(Panel, &str), &RawDecl> = HashMap::new();
    for PanelDecl { panel, decl } in decls {
        let key = (*panel, decl.name.as_str());
        let replace = best.get(&key).is_none_or(|prev| {
            (decl.important, decl.specificity, decl.order)
                >= (prev.important, prev.specificity, prev.order)
        });
        if replace {
            best.insert(key, decl);
        }
    }
    best.into_iter()
        .map(|((panel, name), decl)| {
            let value = expand_var_expr(
                &decl.value,
                vars,
                &mut HashMap::new(),
                &mut HashSet::new(),
                base_theme,
            );
            ((panel, name.to_owned()), value)
        })
        .collect()
}

fn resolve_var_key(
    key: &str,
    raw: &HashMap<String, String>,
    cache: &mut HashMap<String, String>,
    visiting: &mut HashSet<String>,
    base_theme: Theme,
) -> String {
    if let Some(hit) = cache.get(key) {
        return hit.clone();
    }
    if !visiting.insert(key.to_owned()) {
        return String::new();
    }
    let result = if let Some(val) = raw.get(key) {
        expand_var_expr(val, raw, cache, visiting, base_theme)
    } else if let Some(packed) = base_theme.get(key) {
        format_packed_rgba(packed)
    } else if let Some(length) = discord_length_default(key) {
        length.to_owned()
    } else {
        String::new()
    };
    visiting.remove(key);
    cache.insert(key.to_owned(), result.clone());
    result
}

/// Expands all `var(--name[, fallback])` calls inside an expression string.
pub fn expand_var_expr(
    expr: &str,
    raw: &HashMap<String, String>,
    cache: &mut HashMap<String, String>,
    visiting: &mut HashSet<String>,
    base_theme: Theme,
) -> String {
    let mut out = String::with_capacity(expr.len());
    let bytes = expr.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if expr
            .get(i..i + 4)
            .is_some_and(|head| head.eq_ignore_ascii_case("var("))
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'-')
            && let Some(close_rel) = find_matching_paren(&expr[i + 3..])
        {
            let inner = &expr[i + 4..i + 3 + close_rel];
            let parts = split_top_level(inner, ',');
            let var_name = parts.first().copied().unwrap_or("").trim();
            let fallback = if parts.len() > 1 {
                Some(inner[inner.find(',').unwrap() + 1..].trim())
            } else {
                None
            };
            let replacement = if var_name.starts_with("--") {
                let val = resolve_var_key(var_name, raw, cache, visiting, base_theme);
                if !val.is_empty() {
                    val
                } else if let Some(fb) = fallback {
                    expand_var_expr(fb, raw, cache, visiting, base_theme)
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            out.push_str(&replacement);
            i += 3 + close_rel + 1;
            continue;
        }
        let ch = expr[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_matching_paren(s: &str) -> Option<usize> {
    let mut depth = 0i32;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

fn format_packed_rgba(packed: u32) -> String {
    let r = (packed >> 24) & 0xff;
    let g = (packed >> 16) & 0xff;
    let b = (packed >> 8) & 0xff;
    let a = packed & 0xff;
    if a == 0xff {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("rgba({r}, {g}, {b}, {:.3})", a as f32 / 255.0)
    }
}

fn parse_bare_rgb_triplet(s: &str) -> Option<u32> {
    let parts = split_top_level(s.trim(), ',');
    if parts.len() != 3 {
        return None;
    }
    let mut ch = [0u32; 3];
    for (idx, part) in parts.iter().enumerate() {
        let v = part.trim().parse::<f32>().ok()?;
        if !(0.0..=255.0).contains(&v) {
            return None;
        }
        ch[idx] = v.round() as u32;
    }
    Some((ch[0] << 24) | (ch[1] << 16) | (ch[2] << 8) | 0xff)
}

fn is_color_like_var(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    l.contains("color")
        || l.contains("brand")
        || l.contains("accent")
        || l.contains("background")
        || l.contains("bg-")
        || l.contains("text-")
        || l.contains("border")
}

/// Extracts URL string from `url("...")`, `url('...')`, `url(...)`, or bare `"..."`.
pub fn extract_css_url(input: &str) -> Option<String> {
    let s = input.trim();
    let lower = s.to_ascii_lowercase();
    if let Some(pos) = lower.find("url(") {
        let after = &s[pos + 4..];
        let close = after.find(')')?;
        let raw = after[..close].trim().trim_matches('"').trim_matches('\'').trim();
        return sanitize_url(raw);
    }
    if s.starts_with('"') || s.starts_with('\'') {
        let q = s.chars().next()?;
        let rest = &s[1..];
        let close = rest.find(q)?;
        return sanitize_url(rest[..close].trim());
    }
    None
}

fn sanitize_url(raw: &str) -> Option<String> {
    if raw.is_empty() {
        return None;
    }
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("data:") {
        return None;
    }
    Some(raw.to_owned())
}

fn build_font_face(decls: &[(String, String, bool)]) -> Option<FontFaceSpec> {
    let mut family = None;
    let mut url = None;
    let mut weight = 400u16;
    let mut italic = false;

    for (name, val, _) in decls {
        match name.as_str() {
            "font-family" => {
                let cleaned = val.trim().trim_matches('"').trim_matches('\'').trim();
                if !cleaned.is_empty() {
                    family = Some(cleaned.to_owned());
                }
            }
            "src" => {
                // Prefer woff2, then ttf/otf, else first url(...)
                let mut chosen = None;
                for seg in split_top_level(val, ',') {
                    if let Some(u) = extract_css_url(seg) {
                        let low = seg.to_ascii_lowercase();
                        if low.contains("woff2") || u.to_ascii_lowercase().ends_with(".woff2") {
                            chosen = Some(u);
                            break;
                        }
                        if chosen.is_none() {
                            chosen = Some(u);
                        }
                    }
                }
                url = chosen;
            }
            "font-weight" => {
                let first = val.split_whitespace().next().unwrap_or("");
                if first.eq_ignore_ascii_case("bold") {
                    weight = 700;
                } else if let Ok(w) = first.parse::<u16>() {
                    weight = w;
                }
            }
            "font-style" => {
                italic = val.to_ascii_lowercase().contains("italic");
            }
            _ => {}
        }
    }

    Some(FontFaceSpec {
        family: family?,
        url: url?,
        weight,
        italic,
    })
}

fn extract_ui_font(
    vars: &HashMap<String, String>,
    body_props: &HashMap<String, String>,
) -> Option<String> {
    for key in ["--font-primary", "--font", "--font-display", "--main-font"] {
        if let Some(raw) = vars.get(key)
            && let Some(fam) = first_usable_font_family(raw)
        {
            return Some(fam);
        }
    }
    body_props.get("font-family").and_then(|raw| {
        let expanded = expand_var_expr(
            raw,
            vars,
            &mut HashMap::new(),
            &mut HashSet::new(),
            Theme::Darker,
        );
        first_usable_font_family(&expanded)
    })
}

fn extract_code_font(vars: &HashMap<String, String>) -> Option<String> {
    for key in ["--font-code", "--code-font"] {
        if let Some(raw) = vars.get(key)
            && let Some(fam) = first_usable_font_family(raw)
        {
            return Some(fam);
        }
    }
    None
}

fn first_usable_font_family(list: &str) -> Option<String> {
    for part in split_top_level(list, ',') {
        let fam = part.trim().trim_matches('"').trim_matches('\'').trim();
        if fam.is_empty() || fam.contains("var(") {
            continue;
        }
        let low = fam.to_ascii_lowercase();
        if matches!(
            low.as_str(),
            "sans-serif"
                | "serif"
                | "monospace"
                | "system-ui"
                | "ui-sans-serif"
                | "ui-monospace"
                | "inherit"
                | "initial"
                | "unset"
                | "none"
                | "gg sans"
                | "gg mono"
                | "gg sans mono"
                | "noto sans"
                | "helvetica neue"
                | "helvetica"
                | "arial"
        ) {
            continue;
        }
        return Some(fam.to_owned());
    }
    None
}

fn extract_background(vars: &HashMap<String, String>, bg_decls: &[RawDecl]) -> ThemeBackground {
    let mut bg = ThemeBackground {
        opacity: 1.0,
        ..Default::default()
    };

    // 1. Check dedicated CSS background variables (ClearVision, FrostedGlass, Translucence, etc.)
    for key in [
        "--background-image",
        "--app-bg",
        "--wallpaper",
        "--bg-image",
        "--backdrop-image",
    ] {
        if let Some(val) = vars.get(key) {
            if let Some(u) = extract_css_url(val) {
                bg.image_url = Some(u);
                break;
            }
            if let Some(grad) = parse_linear_gradient(val) {
                bg.gradient = Some(grad);
                break;
            }
        }
    }

    // 2. Fallback to `body` / `#app-mount` / `.bg_*` `background-image` / `background` rules. These name different
    //    elements, so a `background: transparent` that clears one of them (Midnight's `body, #app-mount, .app_*`)
    //    does not take away the picture another one carries (its `#app-mount .bg_*`): the winner is picked among
    //    the declarations that carry a picture or a gradient.
    if !bg.is_active() {
        let mut best: Option<(&RawDecl, Option<String>, Option<GradientSpec>)> = None;
        for decl in bg_decls {
            let expanded = expand_var_expr(
                &decl.value,
                vars,
                &mut HashMap::new(),
                &mut HashSet::new(),
                Theme::Darker,
            );
            let url = extract_css_url(&expanded);
            let gradient = url
                .is_none()
                .then(|| parse_linear_gradient(&expanded))
                .flatten();
            if url.is_none() && gradient.is_none() {
                continue;
            }
            let wins = best.as_ref().is_none_or(|(prev, ..)| {
                (decl.important, decl.specificity, decl.order)
                    >= (prev.important, prev.specificity, prev.order)
            });
            if wins {
                best = Some((decl, url, gradient));
            }
        }
        if let Some((_, url, gradient)) = best {
            bg.image_url = url;
            bg.gradient = gradient;
        }
    }

    // 3. Blur radius (`--background-blur`, `--bg-blur`, `--backdrop-blur`)
    for key in ["--background-blur", "--bg-blur", "--backdrop-blur"] {
        if let Some(val) = vars.get(key)
            && let Some((px, false)) = eval_numeric(val)
        {
            bg.blur_px = px.clamp(0.0, 40.0);
            break;
        }
    }

    // 4. Shading / dark overlay (`--background-shading`, `--background-overlay`, `--backdrop-overlay`)
    for key in [
        "--background-shading",
        "--background-overlay",
        "--backdrop-overlay",
        "--bg-overlay",
    ] {
        if let Some(val) = vars.get(key) {
            if let Some(c) = parse_color(val) {
                bg.shading = Some(c);
                break;
            }
            if let Some((num, pct)) = eval_numeric(val) {
                let alpha = (if pct { num / 100.0 } else { num }).clamp(0.0, 0.95);
                let a_byte = (alpha * 255.0).round() as u32;
                bg.shading = Some(a_byte); // black with `a_byte` alpha
                break;
            }
        }
    }

    // 5. Background opacity (`--background-opacity`, `--background-brightness`)
    for key in ["--background-opacity", "--background-brightness"] {
        if let Some(val) = vars.get(key)
            && let Some((num, pct)) = eval_numeric(val)
        {
            bg.opacity = (if pct { num / 100.0 } else { num }).clamp(0.05, 1.0);
            break;
        }
    }

    bg
}

/// Parses `linear-gradient([angle | to <dir>,] color [pos], color [pos], ...)`.
pub fn parse_linear_gradient(input: &str) -> Option<GradientSpec> {
    let lower = input.to_ascii_lowercase();
    let idx = lower.find("linear-gradient(")?;
    let after = &input[idx + "linear-gradient(".len()..];
    let close = find_matching_paren(&input[idx + "linear-gradient".len()..])?;
    let inner = &after[..close - 1];
    let parts = split_top_level(inner, ',');
    if parts.len() < 2 {
        return None;
    }

    let mut angle_deg = 180.0_f32;
    let mut stop_start = 0usize;
    let first = parts[0].trim();
    if let Some(dir) = first.strip_prefix("to ").or_else(|| first.strip_prefix("TO ")) {
        angle_deg = match dir.trim().to_ascii_lowercase().as_str() {
            "top" => 0.0,
            "top right" | "right top" => 45.0,
            "right" => 90.0,
            "bottom right" | "right bottom" => 135.0,
            "bottom" => 180.0,
            "bottom left" | "left bottom" => 225.0,
            "left" => 270.0,
            "top left" | "left top" => 315.0,
            _ => 180.0,
        };
        stop_start = 1;
    } else if matches!(
        first.to_ascii_lowercase().as_str(),
        s if s.ends_with("deg") || s.ends_with("rad") || s.ends_with("turn") || s.ends_with("grad")
    ) && let Some((deg, false)) = eval_numeric(first)
    {
        angle_deg = deg;
        stop_start = 1;
    }

    let mut raw_stops: Vec<(u32, Option<f32>)> = Vec::new();
    for part in &parts[stop_start..] {
        let p = part.trim();
        if let Some(c) = parse_color(p) {
            raw_stops.push((c, None));
            continue;
        }
        // Split trailing percentage (e.g. `#1e1e2e 40%` or `rgba(0,0,0,0.5) 80%`)
        if let Some(sp) = p.rfind(char::is_whitespace) {
            let color_str = p[..sp].trim();
            let pos_str = p[sp..].trim();
            if let (Some(c), Some((pos, true))) = (parse_color(color_str), eval_numeric(pos_str)) {
                raw_stops.push((c, Some((pos / 100.0).clamp(0.0, 1.0))));
            }
        }
    }

    if raw_stops.len() < 2 {
        return None;
    }
    let last = (raw_stops.len() - 1) as f32;
    let stops: Vec<(u32, f32)> = raw_stops
        .into_iter()
        .enumerate()
        .map(|(i, (c, p))| (c, p.unwrap_or(i as f32 / last)))
        .collect();

    Some(GradientSpec { angle_deg, stops })
}

#[cfg(test)]
mod tests {
    use super::{compile_stylesheets, expand_var_expr, extract_imports, parse_linear_gradient};
    use dc_tokens::Theme;
    use std::collections::{HashMap, HashSet};

    #[test]
    fn a_value_with_multibyte_text_next_to_a_var_expands_without_splitting_a_character() {
        let raw = HashMap::from([("--x".to_owned(), "#123456".to_owned())]);
        for expr in ["aé€ var(--x)", "€", "aé€", "ğüş var(--x) çö", "→var(--x)"] {
            let out =
                expand_var_expr(expr, &raw, &mut HashMap::new(), &mut HashSet::new(), Theme::Darker);
            assert_eq!(out.contains("#123456"), expr.contains("var("), "{expr} -> {out}");
        }
    }

    #[test]
    fn resolves_midnight_container_style_and_oklch_and_var_chains() {
        let css = r#"
@import url('https://fonts.googleapis.com/css2?family=Figtree:wght@400;600;700&display=swap');
body {
    --font: 'Figtree', sans-serif;
    --code-font: 'JetBrains Mono', monospace;
}
:root {
    --colors: on;
    --bg-4: oklch(19% 0.01 260);
    --bg-3: oklch(22% 0.01 260);
    --accent-2: #89b4fa;
}
@container style(--colors: on) {
    .theme-dark, .visual-refresh {
        --background-base-low: var(--bg-4);
        --background-base-lower: var(--bg-3);
        --background-brand: var(--accent-2);
        --background-mod-subtle: color-mix(in oklab, var(--accent-2) 15%, transparent);
    }
}
@container style(--colors: off) {
    :root {
        --background-brand: #ff0000 !important;
    }
}
"#;
        let imports = extract_imports(css);
        assert_eq!(imports.len(), 1);
        assert!(imports[0].contains("Figtree"));

        let resolved = compile_stylesheets(&[css], Theme::Darker);
        assert_eq!(resolved.ui_font.as_deref(), Some("Figtree"));
        assert_eq!(resolved.code_font.as_deref(), Some("JetBrains Mono"));
        assert_eq!(resolved.tokens.get("--background-brand"), Some(&0x89b4_faff));
        assert!(resolved.tokens.contains_key("--background-base-low"));
        assert!(resolved.tokens.contains_key("--background-mod-subtle"));
        assert_eq!(resolved.tokens["--background-mod-subtle"] & 0xff, 38);
    }

    #[test]
    fn respects_theme_polarity_and_important_precedence() {
        let css = r#"
.theme-dark { --text-default: #cdd6f4; }
.theme-light { --text-default: #4c4f69; }
:root { --brand-500: #cba6f7 !important; }
.theme-dark { --brand-500: #111111; }
"#;
        let dark = compile_stylesheets(&[css], Theme::Darker);
        assert_eq!(dark.tokens.get("--text-default"), Some(&0xcdd6_f4ff));
        assert_eq!(dark.tokens.get("--brand-500"), Some(&0xcba6_f7ff));

        let light = compile_stylesheets(&[css], Theme::Light);
        assert_eq!(light.tokens.get("--text-default"), Some(&0x4c4f_69ff));
    }

    #[test]
    fn matches_commented_and_not_profile_selectors_from_midnight_and_catppuccin() {
        let css = r#"
/* animations.css */ body, .theme-dark:not(.custom-user-profile-theme) {
    --background-base-low: #1e1e2e;
}
.visual-refresh.theme-dark, .visual-refresh .theme-dark {
    --text-default: #cdd6f4;
}
"#;
        let res = compile_stylesheets(&[css], Theme::Darker);
        assert_eq!(res.tokens.get("--background-base-low"), Some(&0x1e1e_2eff));
        assert_eq!(res.tokens.get("--text-default"), Some(&0xcdd6_f4ff));
    }

    #[test]
    fn extracts_clearvision_background_and_gradient_and_font_face() {
        let css = r#"
@font-face {
    font-family: 'InterCustom';
    font-weight: 600;
    font-style: normal;
    src: url('https://cdn.example.com/inter.woff2') format('woff2');
}
:root {
    --background-image: url('https://example.com/wallpaper.png');
    --background-blur: 6px;
    --background-shading: rgba(10, 12, 18, 0.65);
    --main-color: #2780e6;
}
"#;
        let res = compile_stylesheets(&[css], Theme::Darker);
        assert_eq!(
            res.background.image_url.as_deref(),
            Some("https://example.com/wallpaper.png")
        );
        assert!((res.background.blur_px - 6.0).abs() < 1e-4);
        assert_eq!(res.background.shading, Some(0x0a0c_12a6));
        assert_eq!(res.tokens.get("--brand-500"), Some(&0x2780_e6ff));
        assert_eq!(res.font_faces.len(), 1);
        assert_eq!(res.font_faces[0].family, "InterCustom");
        assert_eq!(res.font_faces[0].weight, 600);

        let grad = parse_linear_gradient("linear-gradient(135deg, #1e1e2e 0%, #313244 100%)").unwrap();
        assert_eq!(grad.angle_deg, 135.0);
        assert_eq!(grad.stops.len(), 2);
    }

    #[test]
    #[ignore = "reads real theme CSS files from DC_THEMES_QA_DIR when manually run"]
    fn qa_real_world_themes_report() {
        let dir = std::env::var("DC_THEMES_QA_DIR").expect("DC_THEMES_QA_DIR");
        let p = std::path::Path::new(&dir);
        let cat = std::fs::read_to_string(p.join("catppuccin_mocha.css")).unwrap();
        let cat_res = compile_stylesheets(&[&cat], Theme::Darker);
        println!(
            "Catppuccin Mocha: tokens={}, vars={}, bg_low={:08x?}, brand={:08x?}, text={:08x?}",
            cat_res.tokens.len(),
            cat_res.vars.len(),
            cat_res.tokens.get("--background-base-low"),
            cat_res.tokens.get("--brand-500"),
            cat_res.tokens.get("--text-default"),
        );

        let mid_base = std::fs::read_to_string(p.join("midnight_base.css")).unwrap();
        let mid_theme = std::fs::read_to_string(p.join("midnight_theme.css")).unwrap();
        let mid_res = compile_stylesheets(&[&mid_base, &mid_theme], Theme::Darker);
        println!(
            "Midnight: tokens={}, vars={}, ui_font={:?}, bg_low={:08x?}, brand={:08x?}, text={:08x?}",
            mid_res.tokens.len(),
            mid_res.vars.len(),
            mid_res.ui_font,
            mid_res.tokens.get("--background-base-low"),
            mid_res.tokens.get("--background-brand"),
            mid_res.tokens.get("--text-default"),
        );

        let cv_base = std::fs::read_to_string(p.join("clearvision_base.css")).unwrap();
        let cv_theme = std::fs::read_to_string(p.join("clearvision_theme.css")).unwrap();
        let cv_res = compile_stylesheets(&[&cv_base, &cv_theme], Theme::Darker);
        println!(
            "ClearVision v7: tokens={}, vars={}, ui_font={:?}, bg_img={:?}, blur={}, shading={:08x?}, brand={:08x?}",
            cv_res.tokens.len(),
            cv_res.vars.len(),
            cv_res.ui_font,
            cv_res.background.image_url,
            cv_res.background.blur_px,
            cv_res.background.shading,
            cv_res.tokens.get("--brand-500"),
        );
    }

    #[test]
    fn separated_input_reads_the_border_from_the_message_list() {
        let css = r#"
            body { --custom-chatbar: separated; }
            @container body style(--custom-chatbar: separated) {
                .chatContent_z_gUBg { border-radius: 0; border: none; }
                .messagesWrapper_8AE1Qq {
                    border-radius: 13px;
                    border: 1px solid #224466;
                    background-color: #112233;
                }
            }
        "#;
        let layout = compile_stylesheets(&[PANELS_CSS, css], Theme::Darker)
            .layout
            .unwrap();
        assert_eq!(layout.radius, 13.);
        assert_eq!(layout.border_width, 1.);
        assert_eq!(layout.border_color, Some(0x224466ff));
        assert_eq!(layout.background, Some(0x112233ff));
        let normal = "body { --custom-chatbar: off; }";
        let layout = compile_stylesheets(&[PANELS_CSS, css, normal], Theme::Darker)
            .layout
            .unwrap();
        assert_eq!(layout.radius, 16.);
        assert_eq!(layout.border_width, 2.);
    }

    #[test]
    fn panel_options_follow_the_cascade_and_ignore_unknown_masks() {
        let options = r#"
            body {
                --custom-window-controls: on;
                --window-control-size: 14px;
                --idle: #ffaa00;
                --online: #00dd44;
                --dnd: #cc3344;
                --top-bar-height: var(--gap);
                --top-bar-button-position: titlebar;
                --custom-chatbar: separated;
                --chatbar-height: 47px;
                --custom-dms-icon: custom;
                --dms-icon-svg-url: url('https://refact0r.github.io/midnight-discord/assets/Font_Awesome_5_solid_moon.svg');
                --dms-icon-svg-size: 90%;
                --dms-icon-color-before: var(--online);
            }
        "#;
        let resolved = compile_stylesheets(&[PANELS_CSS, options], Theme::Darker);
        let shell = resolved.layout.unwrap().shell;
        assert!(shell.chat_header_bar);
        assert_eq!(shell.top_gap, Some(10.));
        assert_eq!(shell.control_size, Some(14.));
        assert_eq!(
            shell.control_colors,
            [Some(0xffaa00ff), Some(0x00dd44ff), Some(0xcc3344ff)]
        );
        assert_eq!(shell.home_icon, crate::layout::HomeIcon::Moon);
        assert_eq!(shell.home_color, Some(0x00dd44ff));
        assert!((shell.home_size.unwrap() - 23.4).abs() < 0.01);
        assert!(shell.separate_input);
        assert_eq!(shell.input_height, Some(47.));
        let override_css = r#"body {
            --custom-window-controls: off;
            --custom-chatbar: off;
            --chatbar-height: 4000px;
            --dms-icon-svg-url: url(unknown.svg);
            --top-bar-button-position: off;
        }"#;
        let resolved = compile_stylesheets(&[PANELS_CSS, options, override_css], Theme::Darker);
        let shell = resolved.layout.unwrap().shell;
        assert!(!shell.chat_header_bar && !shell.separate_input);
        assert!(shell.control_size.is_none());
        assert_eq!(shell.input_height, Some(80.));
        assert_eq!(shell.home_icon, crate::layout::HomeIcon::Standard);
        assert!(
            compile_stylesheets(&[options], Theme::Darker)
                .layout
                .is_none()
        );
    }

    /// The floating-panel pattern of Midnight's `main.css` and `user-panel.css`: a panel rule listing the main
    /// window's boxes among other selectors, margins in `var(--gap)`, a toggle declared with `@property`.
    const PANELS_CSS: &str = r#"
@property --small-user-panel { syntax: 'off | on'; inherits: false; initial-value: off; }
body {
    --gap: 10px;
    --border-thickness: 2px;
    --border-subtle: #ff0000;
}
.container_rhYbEd > .toolbar_rhYbEd,
.guilds_pog62O,
.sidebarList_pog62O,
.chatContent_z_gUBg,
.container_86es0b {
    background-color: var(--background-base-lower);
    border-radius: var(--radius-lg);
    border: var(--border-thickness) solid var(--border-subtle);
    &:hover { border-color: #00ff00; }
}
.guilds_pog62O:hover { margin-right: 99px; }
.sidebar_pog62O { margin: 0 var(--gap) var(--gap) var(--gap); }
.guilds_pog62O {
    margin-bottom: calc(var(--custom-app-panels-height, 0) + var(--gap));
    margin-right: var(--gap);
}
.container_86es0b { margin-left: var(--gap); }
@container body style(--small-user-panel: on) {
    .guilds_pog62O { margin-bottom: 0; }
}
"#;

    #[test]
    fn panel_rules_give_the_floating_layout() {
        let res = compile_stylesheets(&[PANELS_CSS], Theme::Darker);
        let layout = res.layout.expect("layout");
        assert_eq!(layout.gap, 10.);
        // `--radius-lg` is the official client's 16px when the theme leaves it alone.
        assert_eq!(layout.radius, 16.);
        assert_eq!(layout.border_width, 2.);
        assert_eq!(layout.border_color, Some(0xff00_00ff));
        assert_eq!(
            layout.background,
            Some(Theme::Darker.color("--background-base-lower"))
        );
        // `@property`'s `off` keeps the server list above the user panel.
        assert!(!layout.rail_full_height);

        let small = format!("{PANELS_CSS}\nbody {{ --small-user-panel: on; }}");
        let res = compile_stylesheets(&[&small], Theme::Darker);
        assert!(res.layout.expect("layout").rail_full_height);
    }

    #[test]
    fn no_layout_without_space_between_panels() {
        assert_eq!(compile_stylesheets(&[], Theme::Darker).layout, None);
        let css = r#"
.chatContent_z_gUBg { border-radius: 8px; border: 1px solid red; }
.guilds_pog62O.extra_x { margin-right: 12px; }
.wrapper .guilds_pog62O { margin-right: 12px; }
.guilds_pog62O + div { margin-right: 12px; }
"#;
        assert_eq!(compile_stylesheets(&[css], Theme::Darker).layout, None);
        let scoped = "#app-mount .theme-dark .guilds_pog62O { margin-right: var(--space-8); }";
        assert_eq!(
            compile_stylesheets(&[scoped], Theme::Darker)
                .layout
                .map(|l| l.gap),
            Some(8.)
        );
    }

    #[test]
    fn property_initial_value_switches_container_blocks() {
        let css = r#"
@property --colors { syntax: 'off | on'; inherits: false; initial-value: on; }
@container root style(--colors: on) {
    .theme-dark { --background-brand: #123456; }
}
"#;
        let res = compile_stylesheets(&[css], Theme::Darker);
        assert_eq!(res.tokens.get("--background-brand"), Some(&0x1234_56ff));
        let off = format!("{css}\n:root {{ --colors: off; }}");
        let res = compile_stylesheets(&[&off], Theme::Darker);
        assert_ne!(res.tokens.get("--background-brand"), Some(&0x1234_56ff));
    }

    #[test]
    fn a_transparent_root_background_does_not_hide_the_wallpaper_layer() {
        // Midnight's `background-image.css` and the end of its `main.css`.
        let css = r#"
body { --background-image: on; --background-image-url: url('https://example.com/iceland.jpg'); }
@container body style(--background-image: on) {
    #app-mount .bg_Fd0FEH { background: var(--background-image-url); background-size: cover; }
}
.app_QbT-Jy, #app-mount, body { background: transparent !important; }
"#;
        let res = compile_stylesheets(&[css], Theme::Darker);
        assert_eq!(
            res.background.image_url.as_deref(),
            Some("https://example.com/iceland.jpg")
        );
        let off = css.replacen("--background-image: on", "--background-image: off", 1);
        assert!(
            !compile_stylesheets(&[&off], Theme::Darker)
                .background
                .is_active()
        );
    }
}
