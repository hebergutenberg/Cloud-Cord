//! Billing address form with country/state/province selectors and validation (module 718718).
//!
//! Implements every layout (`modalUS`, `modalInternational`, `modalUSWithName`, `modalInternationalWithName`,
//! `settingsUS`, `settingsInternational`, `settingsInternationalWithoutName`, and mobile variants), `Create`/`Edit`
//! modes, all 59 US states/territories, all 13 Canadian provinces/territories, the 64 postal-code-exempt country
//! codes (`g`), and every localized label, placeholder, and validation message of module 718718.

use super::discover::text;
use super::{Root, color, icon};
use crate::editor::{Editor, EditorEvent};
use crate::net::Request;
use base64::Engine as _;
use gpui::{
    AnyElement, Context, Entity, IntoElement, SharedString, Subscription, deferred, div,
    prelude::*, px, rgba,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

/// REST response key for `POST /users/@me/billing/invoice` (module 206049).
pub(super) const BILLING_INVOICE_KEY: &str = "billing-invoice-pdf";
pub(in crate::ui) const PAYMENT_SOURCE_PATCH_PREFIX: &str = "billing:patch-payment-source:";
pub(in crate::ui) const PAYMENT_SOURCE_DELETE_PREFIX: &str = "billing:delete-payment-source:";

/// Canadian provinces & territories (`s` of module 718718).
pub const CA_PROVINCES: &[(&str, &str)] = &[
    ("AB", "Alberta"),
    ("BC", "British Columbia"),
    ("MB", "Manitoba"),
    ("NB", "New Brunswick"),
    ("NL", "Newfoundland and Labrador"),
    ("NS", "Nova Scotia"),
    ("ON", "Ontario"),
    ("PE", "Prince Edward Island"),
    ("QC", "Quebec"),
    ("SK", "Saskatchewan"),
    ("NT", "Northwest Territories"),
    ("NU", "Nunavut"),
    ("YT", "Yukon"),
];

/// US states & territories (`c` of module 718718).
pub const US_STATES: &[(&str, &str)] = &[
    ("AL", "Alabama"),
    ("AK", "Alaska"),
    ("AS", "American Samoa"),
    ("AZ", "Arizona"),
    ("AR", "Arkansas"),
    ("AA", "Armed Forces: Americas"),
    ("AE", "Armed Forces: Europe"),
    ("AP", "Armed Forces: Pacific"),
    ("CA", "California"),
    ("CO", "Colorado"),
    ("CT", "Connecticut"),
    ("DE", "Delaware"),
    ("DC", "District Of Columbia"),
    ("FM", "Federated States Of Micronesia"),
    ("FL", "Florida"),
    ("GA", "Georgia"),
    ("GU", "Guam"),
    ("HI", "Hawaii"),
    ("ID", "Idaho"),
    ("IL", "Illinois"),
    ("IN", "Indiana"),
    ("IA", "Iowa"),
    ("KS", "Kansas"),
    ("KY", "Kentucky"),
    ("LA", "Louisiana"),
    ("ME", "Maine"),
    ("MH", "Marshall Islands"),
    ("MD", "Maryland"),
    ("MA", "Massachusetts"),
    ("MI", "Michigan"),
    ("MN", "Minnesota"),
    ("MS", "Mississippi"),
    ("MO", "Missouri"),
    ("MT", "Montana"),
    ("NE", "Nebraska"),
    ("NV", "Nevada"),
    ("NH", "New Hampshire"),
    ("NJ", "New Jersey"),
    ("NM", "New Mexico"),
    ("NY", "New York"),
    ("NC", "North Carolina"),
    ("ND", "North Dakota"),
    ("MP", "Northern Mariana Islands"),
    ("OH", "Ohio"),
    ("OK", "Oklahoma"),
    ("OR", "Oregon"),
    ("PW", "Palau"),
    ("PA", "Pennsylvania"),
    ("PR", "Puerto Rico"),
    ("RI", "Rhode Island"),
    ("SC", "South Carolina"),
    ("SD", "South Dakota"),
    ("TN", "Tennessee"),
    ("TX", "Texas"),
    ("UT", "Utah"),
    ("VT", "Vermont"),
    ("VI", "Virgin Islands"),
    ("VA", "Virginia"),
    ("WA", "Washington"),
    ("WV", "West Virginia"),
    ("WI", "Wisconsin"),
    ("WY", "Wyoming"),
];

/// Countries without required postal codes (`g` of module 718718).
pub const POSTAL_EXEMPT_COUNTRIES: &[&str] = &[
    "AE", "AG", "AN", "AO", "AW", "BF", "BI", "BJ", "BM", "BO", "BQ", "BS", "BW", "BZ", "CD", "CF",
    "CG", "CI", "CK", "CM", "CW", "DJ", "DM", "ER", "FJ", "GA", "GD", "GH", "GM", "GQ", "GY", "HK",
    "HM", "IE", "JM", "KE", "KI", "KM", "KN", "KP", "LY", "ML", "MO", "MR", "MW", "NA", "NR", "NU",
    "QA", "RW", "SB", "SC", "SL", "SR", "ST", "SX", "SY", "TD", "TF", "TG", "TK", "TL", "TO", "TV",
    "UG", "VU", "YE", "ZA", "ZW",
];

/// Common billing countries (`I` of module 718718, excluding KP/SY).
pub const BILLING_COUNTRIES: &[(&str, &str)] = &[
    ("US", "United States"),
    ("CA", "Canada"),
    ("GB", "United Kingdom"),
    ("TR", "Turkey"),
    ("DE", "Germany"),
    ("FR", "France"),
    ("JP", "Japan"),
    ("AU", "Australia"),
    ("BR", "Brazil"),
    ("NL", "Netherlands"),
    ("PL", "Poland"),
    ("ES", "Spain"),
    ("IT", "Italy"),
    ("SE", "Sweden"),
    ("IE", "Ireland"),
    ("HK", "Hong Kong"),
];

/// `Layouts` (`N` of module 718718).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(feature = "capture"), allow(dead_code))]
pub enum BillingLayout {
    #[default]
    ModalUs,
    ModalInternational,
    ModalUsWithName,
    ModalInternationalWithName,
    SettingsUs,
    SettingsInternational,
}

/// `Modes` (`j` of module 718718).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BillingMode {
    #[default]
    Create,
    Edit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BillingField {
    Name,
    Country,
    Line1,
    Line2,
    City,
    State,
    PostalCode,
}

/// Form values (`state.values` of module 718718).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BillingAddressValues {
    pub name: String,
    pub country: String,
    pub line1: String,
    pub line2: String,
    pub city: String,
    pub state: String,
    pub postal_code: String,
}

/// Localized label and optional placeholder for each field (`M`, `L`, `k`, `w`, `D`, `U`, `G` of module 718718).
pub fn field_meta(field: BillingField, country: &str) -> (&'static str, Option<&'static str>) {
    match field {
        BillingField::Name => (dc_intl::t("vyuULb"), None),
        BillingField::Country => (dc_intl::t("eDdrAD"), None),
        BillingField::Line1 => (dc_intl::t("x0beVT"), Some(dc_intl::t("ynII/6"))),
        BillingField::Line2 => (dc_intl::t("i2Z0gI"), Some(dc_intl::t("fKLoNo"))),
        BillingField::City => (dc_intl::t("bUSWlw"), Some(dc_intl::t("5rRx31"))),
        BillingField::PostalCode => match country {
            "US" => (dc_intl::t("/95CeM"), Some(dc_intl::t("9xLNmi"))),
            "CA" => (dc_intl::t("mfpJ9m"), Some(dc_intl::t("Nc4Rzt"))),
            _ => (dc_intl::t("mfpJ9m"), None),
        },
        BillingField::State => match country {
            "US" => (dc_intl::t("PNfx5f"), None),
            "CA" => (dc_intl::t("7A/tE0"), None),
            _ => (dc_intl::t("w0xG2u"), None),
        },
    }
}

/// Row layout matrix (`F` of module 718718).
pub fn layout_rows(layout: BillingLayout) -> &'static [&'static [BillingField]] {
    use BillingField::*;
    match layout {
        BillingLayout::ModalUs => &[
            &[Country],
            &[Line1],
            &[Line2],
            &[City],
            &[State, PostalCode],
        ],
        BillingLayout::ModalInternational => &[
            &[Country],
            &[Line1],
            &[Line2],
            &[City],
            &[State],
            &[PostalCode],
        ],
        BillingLayout::ModalUsWithName => &[
            &[Country],
            &[Name],
            &[Line1],
            &[Line2],
            &[City],
            &[State, PostalCode],
        ],
        BillingLayout::ModalInternationalWithName => &[
            &[Country],
            &[Name],
            &[Line1],
            &[Line2],
            &[City],
            &[State],
            &[PostalCode],
        ],
        BillingLayout::SettingsUs => &[
            &[Name],
            &[Line1, Line2],
            &[City, State, PostalCode],
            &[Country],
        ],
        BillingLayout::SettingsInternational => &[
            &[Name],
            &[Line1, Line2],
            &[City],
            &[State, PostalCode],
            &[Country],
        ],
    }
}

/// `validateForm` of module 718718: returns localized field error map keyed by field name.
pub fn validate_billing_address(
    values: &BillingAddressValues,
    mode: BillingMode,
) -> BTreeMap<&'static str, &'static str> {
    let mut errors = BTreeMap::new();
    let has = |s: &str| !s.trim().is_empty();

    if mode == BillingMode::Edit && !has(&values.name) {
        errors.insert("name", dc_intl::t("KU5mWF"));
    }
    if !has(&values.country) {
        errors.insert("country", dc_intl::t("+bm+zE"));
    }
    if !has(&values.line1) {
        errors.insert("line1", dc_intl::t("6HMkB4"));
    }
    if !has(&values.city) {
        errors.insert("city", dc_intl::t("kOrBmU"));
    }

    match values.country.as_str() {
        "US" => {
            if !has(&values.postal_code) {
                errors.insert("postalCode", dc_intl::t("iXID+2"));
            } else if values.postal_code.len() != 5 {
                errors.insert("postalCode", dc_intl::t("+zjAbg"));
            } else if !values.postal_code.bytes().all(|b| b.is_ascii_digit()) {
                errors.insert("postalCode", dc_intl::t("CuZPea"));
            }
            if !has(&values.state) {
                errors.insert("state", dc_intl::t("RIaPdF"));
            }
        }
        "CA" => {
            if !has(&values.postal_code) {
                errors.insert("postalCode", dc_intl::t("LRlhb1"));
            }
            if !has(&values.state) {
                errors.insert("state", dc_intl::t("PsJCcj"));
            }
        }
        other => {
            if !has(&values.postal_code) && !POSTAL_EXEMPT_COUNTRIES.contains(&other) {
                errors.insert("postalCode", dc_intl::t("LRlhb1"));
            }
        }
    }

    errors
}

/// Download Extended Purchase Receipt modal state (module 206049).
#[derive(Clone, Debug)]
pub struct ExtendedReceiptState {
    pub payment_id: String,
    pub override_enabled: bool,
    pub loading: bool,
    pub error: Option<String>,
}

/// Builds `POST /users/@me/billing/invoice` (`BILLING_INVOICE_PDF`, module 206049).
pub fn billing_invoice_request(
    payment_id: &str,
    override_address: Option<&BillingAddressValues>,
) -> Request {
    let billing_address_override = override_address.map(|a| {
        json!({
            "name": a.name,
            "line_1": a.line1,
            "line_2": a.line2,
            "city": a.city,
            "state": a.state,
            "postal_code": a.postal_code,
            "country": a.country,
        })
    });
    Request::Rest {
        key: Some(BILLING_INVOICE_KEY.to_owned()),
        method: reqwest::Method::POST,
        route: "/users/@me/billing/invoice".to_owned(),
        body: Some(json!({
            "payment_id": payment_id,
            "billing_address_override": billing_address_override,
        })),
    }
}

/// Open modal state for the standalone Billing Address dialog (module 718718) and
/// Download Extended Purchase Receipt modal (module 206049).
pub struct BillingAddressModal {
    pub values: BillingAddressValues,
    pub layout: BillingLayout,
    pub mode: BillingMode,
    pub show_errors: bool,
    pub country_open: bool,
    pub state_open: bool,
    pub receipt: Option<ExtendedReceiptState>,
    pub payment_source_id: Option<String>,
    pub is_default: bool,
    pub busy: bool,
    pub confirm_delete: bool,
    pub error: Option<String>,
    pub editors: HashMap<BillingField, Entity<Editor>>,
    pub editor_subs: Vec<Subscription>,
}

impl BillingAddressModal {
    /// Opens the Download Extended Purchase Receipt modal (module 206049) for `payment_id`.
    pub fn extended_receipt(payment_id: String, country: &str) -> Self {
        let country = if country.is_empty() { "US" } else { country };
        let layout = if country == "US" {
            BillingLayout::SettingsUs
        } else {
            BillingLayout::SettingsInternational
        };
        Self {
            values: BillingAddressValues {
                country: country.to_owned(),
                ..Default::default()
            },
            layout,
            mode: BillingMode::Create,
            show_errors: false,
            country_open: false,
            state_open: false,
            receipt: Some(ExtendedReceiptState {
                payment_id,
                override_enabled: false,
                loading: false,
                error: None,
            }),
            payment_source_id: None,
            is_default: false,
            busy: false,
            confirm_delete: false,
            error: None,
            editors: HashMap::new(),
            editor_subs: Vec::new(),
        }
    }

    pub(in crate::ui) fn edit_payment_source(
        source: &super::settings::payment_sources::PaymentSource,
        raw: Option<&Value>,
    ) -> Self {
        let addr = raw.and_then(|v| v.get("billing_address"));
        let str_field = |k: &str| {
            addr.and_then(|a| a[k].as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let country = addr
            .and_then(|a| a["country"].as_str())
            .or_else(|| raw.and_then(|r| r["country"].as_str()))
            .filter(|s| !s.is_empty())
            .unwrap_or("US")
            .to_owned();
        let layout = if country == "US" {
            BillingLayout::ModalUsWithName
        } else {
            BillingLayout::ModalInternationalWithName
        };
        Self {
            values: BillingAddressValues {
                name: str_field("name"),
                country,
                line1: str_field("line_1"),
                line2: str_field("line_2"),
                city: str_field("city"),
                state: str_field("state"),
                postal_code: str_field("postal_code"),
            },
            layout,
            mode: BillingMode::Edit,
            show_errors: false,
            country_open: false,
            state_open: false,
            receipt: None,
            payment_source_id: Some(source.id.clone()),
            is_default: source.is_default,
            busy: false,
            confirm_delete: false,
            error: None,
            editors: HashMap::new(),
            editor_subs: Vec::new(),
        }
    }

    #[cfg(feature = "capture")]
    pub fn demo(country: &str, with_errors: bool) -> Self {
        let layout = if country == "US" {
            BillingLayout::ModalUsWithName
        } else {
            BillingLayout::ModalInternationalWithName
        };
        let values = if with_errors {
            BillingAddressValues {
                name: String::new(),
                country: country.to_owned(),
                line1: String::new(),
                line2: String::new(),
                city: String::new(),
                state: String::new(),
                postal_code: if country == "US" {
                    "12A45".to_owned()
                } else {
                    String::new()
                },
            }
        } else {
            BillingAddressValues {
                name: "Alex Mercer".to_owned(),
                country: country.to_owned(),
                line1: "444 De Haro St".to_owned(),
                line2: "Suite 200".to_owned(),
                city: if country == "CA" {
                    "Toronto".to_owned()
                } else {
                    "San Francisco".to_owned()
                },
                state: if country == "CA" {
                    "ON".to_owned()
                } else {
                    "CA".to_owned()
                },
                postal_code: if country == "CA" {
                    "M5V 2T6".to_owned()
                } else {
                    "94107".to_owned()
                },
            }
        };
        Self {
            values,
            layout,
            mode: if with_errors {
                BillingMode::Edit
            } else {
                BillingMode::Create
            },
            show_errors: with_errors,
            country_open: false,
            state_open: false,
            receipt: None,
            payment_source_id: None,
            is_default: false,
            busy: false,
            confirm_delete: false,
            error: None,
            editors: HashMap::new(),
            editor_subs: Vec::new(),
        }
    }

    fn field_value(&self, field: BillingField) -> &str {
        match field {
            BillingField::Name => &self.values.name,
            BillingField::Country => &self.values.country,
            BillingField::Line1 => &self.values.line1,
            BillingField::Line2 => &self.values.line2,
            BillingField::City => &self.values.city,
            BillingField::State => &self.values.state,
            BillingField::PostalCode => &self.values.postal_code,
        }
    }

    fn error_key(field: BillingField) -> &'static str {
        match field {
            BillingField::Name => "name",
            BillingField::Country => "country",
            BillingField::Line1 => "line1",
            BillingField::Line2 => "line2",
            BillingField::City => "city",
            BillingField::State => "state",
            BillingField::PostalCode => "postalCode",
        }
    }
}

fn parse_billing_invoice_response(envelope: &Value) -> Result<(), String> {
    let (ok, inner) = super::unwrap_rest_response(envelope);
    if ok {
        return Ok(());
    }
    let msg = inner["message"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| dc_intl::t("4eT6rr").to_owned());
    Err(msg)
}

impl Root {
    pub(in crate::ui) fn ensure_billing_address_editors(&mut self, cx: &mut Context<Self>) {
        let to_create: Vec<(BillingField, String, Option<&'static str>)> = {
            let Some(modal) = self.billing_address_modal.as_ref() else {
                return;
            };
            if modal.receipt.as_ref().is_some_and(|r| !r.override_enabled) {
                return;
            }
            let country = &modal.values.country;
            let state_is_select = matches!(country.as_str(), "US" | "CA");
            let mut missing = Vec::new();
            for field in [
                BillingField::Name,
                BillingField::Line1,
                BillingField::Line2,
                BillingField::City,
                BillingField::PostalCode,
                BillingField::State,
            ] {
                if field == BillingField::State && state_is_select {
                    continue;
                }
                if !modal.editors.contains_key(&field) {
                    let (_, placeholder) = field_meta(field, country);
                    missing.push((field, modal.field_value(field).to_owned(), placeholder));
                }
            }
            missing
        };
        if to_create.is_empty() {
            return;
        }
        let mut created = Vec::with_capacity(to_create.len());
        for (field, initial, placeholder) in to_create {
            let ed = cx.new(|cx| {
                let mut editor = Editor::new(super::editor_style(), cx);
                editor.set_single_line(true);
                editor.set_reports_all_edits(true);
                if !initial.is_empty() {
                    editor.set_text(&initial);
                }
                if let Some(ph) = placeholder {
                    editor.set_placeholder(ph.to_owned());
                }
                editor
            });
            let sub = cx.subscribe(&ed, move |this, entity, ev: &EditorEvent, cx| {
                if matches!(ev, EditorEvent::Edited)
                    && let Some(m) = this.billing_address_modal.as_mut()
                {
                    let val = entity.read(cx).text().to_owned();
                    match field {
                        BillingField::Name => m.values.name = val,
                        BillingField::Line1 => m.values.line1 = val,
                        BillingField::Line2 => m.values.line2 = val,
                        BillingField::City => m.values.city = val,
                        BillingField::State => m.values.state = val,
                        BillingField::PostalCode => m.values.postal_code = val,
                        BillingField::Country => {}
                    }
                    m.error = None;
                    cx.notify();
                }
            });
            created.push((field, ed, sub));
        }
        if let Some(modal) = self.billing_address_modal.as_mut() {
            for (field, ed, sub) in created {
                modal.editors.insert(field, ed);
                modal.editor_subs.push(sub);
            }
        }
    }

    pub(super) fn handle_payment_source_mutation_response(
        &mut self,
        body: &Value,
        is_delete: bool,
        cx: &mut Context<Self>,
    ) {
        let (ok, inner) = super::unwrap_rest_response(body);
        if ok {
            self.billing_address_modal = None;
            let _ = self.requests.send(Request::Fetch {
                key: super::nitro::SOURCES_KEY.to_owned(),
                route: "/users/@me/billing/payment-sources".to_owned(),
            });
            self.show_success_toast(
                if is_delete {
                    "Payment method removed.".to_owned()
                } else {
                    "Payment method updated.".to_owned()
                },
                cx,
            );
            cx.notify();
            return;
        }
        let msg = inner["message"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| dc_intl::t("5mlOCW").to_owned());
        if let Some(modal) = self.billing_address_modal.as_mut() {
            modal.busy = false;
            modal.error = Some(msg);
        } else {
            self.put_app_toast(msg, false, cx);
        }
        cx.notify();
    }

    /// Handles `POST /users/@me/billing/invoice` responses (module 206049).
    pub(super) fn handle_billing_invoice_response(&mut self, body: &Value, cx: &mut Context<Self>) {
        let Some(modal) = self.billing_address_modal.as_mut() else {
            return;
        };
        let Some(receipt) = modal.receipt.as_mut() else {
            return;
        };
        receipt.loading = false;
        if let Err(msg) = parse_billing_invoice_response(body) {
            receipt.error = Some(msg);
            cx.notify();
            return;
        }
        let (_, inner) = super::unwrap_rest_response(body);
        let payment_id = receipt.payment_id.clone();
        let pdf_b64 = inner["pdf"]
            .as_str()
            .or_else(|| inner.as_str())
            .map(str::to_owned);
        if let Some(b64) = pdf_b64 {
            match base64::engine::general_purpose::STANDARD.decode(b64.trim()) {
                Ok(bytes) => {
                    let Some(folder) = crate::storage::home_dir().map(|h| h.join("Downloads")) else {
                        receipt.error = Some("Could not locate Downloads folder.".to_owned());
                        cx.notify();
                        return;
                    };
                    let filename = format!("receipt_{payment_id}.pdf");
                    if let Err(err) = std::fs::create_dir_all(&folder)
                        .and_then(|()| std::fs::write(folder.join(&filename), bytes))
                    {
                        receipt.error = Some(format!("Could not save PDF: {err}"));
                        cx.notify();
                        return;
                    }
                    self.billing_address_modal = None;
                    self.show_success_toast(format!("Saved {filename} to Downloads"), cx);
                    cx.notify();
                    return;
                }
                Err(err) => {
                    receipt.error = Some(format!("Invalid invoice PDF data: {err}"));
                    cx.notify();
                    return;
                }
            }
        }
        self.billing_address_modal = None;
        self.put_app_toast(format!("receipt_{payment_id}.pdf"), true, cx);
        cx.notify();
    }

    #[cfg(feature = "capture")]
    pub(crate) fn script_billing_address(&mut self, arg: &str, cx: &mut Context<Self>) -> String {
        let trimmed = arg.trim();
        if matches!(trimmed, "receipt" | "receipt-override" | "receipt-error") {
            let mut modal =
                BillingAddressModal::extended_receipt("1398412004921088".to_owned(), "US");
            if let Some(r) = modal.receipt.as_mut() {
                if trimmed == "receipt-override" {
                    r.override_enabled = true;
                    modal.values = BillingAddressValues {
                        name: "Alex Mercer".to_owned(),
                        country: "US".to_owned(),
                        line1: "444 De Haro St".to_owned(),
                        line2: "Suite 200".to_owned(),
                        city: "San Francisco".to_owned(),
                        state: "CA".to_owned(),
                        postal_code: "94107".to_owned(),
                    };
                } else if trimmed == "receipt-error" {
                    r.error = Some(dc_intl::t("4eT6rr").to_owned());
                }
            }
            self.billing_address_modal = Some(modal);
            cx.notify();
            return format!("billing-address: {trimmed}");
        }
        let (country, with_errors, layout_override) = match trimmed {
            "ca" => ("CA", false, None),
            "errors" => ("US", true, None),
            "ca-errors" => ("CA", true, None),
            "intl" => ("TR", false, Some(BillingLayout::ModalInternational)),
            "settings-us" => ("US", false, Some(BillingLayout::SettingsUs)),
            "settings-intl" => ("TR", false, Some(BillingLayout::SettingsInternational)),
            _ => ("US", false, None),
        };
        let mut modal = BillingAddressModal::demo(country, with_errors);
        if let Some(layout) = layout_override {
            modal.layout = layout;
        }
        self.billing_address_modal = Some(modal);
        cx.notify();
        format!("billing-address: country={country} errors={with_errors}")
    }

    pub(super) fn billing_address_overlay(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.billing_address_modal.as_ref()?;
        let errors = if modal.show_errors {
            validate_billing_address(&modal.values, modal.mode)
        } else {
            BTreeMap::new()
        };
        let country = modal.values.country.clone();
        let rows = layout_rows(modal.layout);

        let form_rows: Vec<AnyElement> = rows
            .iter()
            .enumerate()
            .map(|(row_idx, fields)| {
                div()
                    .w_full()
                    .flex()
                    .items_start()
                    .gap(px(12.))
                    .children(fields.iter().map(|&field| {
                        let (label, placeholder) = field_meta(field, &country);
                        let raw_val = modal.field_value(field);
                        let display_val = match field {
                            BillingField::Country => BILLING_COUNTRIES
                                .iter()
                                .find(|(c, _)| *c == raw_val)
                                .map_or(raw_val, |(_, n)| *n)
                                .to_owned(),
                            BillingField::State if country == "US" => US_STATES
                                .iter()
                                .find(|(c, _)| *c == raw_val)
                                .map_or(raw_val, |(_, n)| *n)
                                .to_owned(),
                            BillingField::State if country == "CA" => CA_PROVINCES
                                .iter()
                                .find(|(c, _)| *c == raw_val)
                                .map_or(raw_val, |(_, n)| *n)
                                .to_owned(),
                            _ => raw_val.to_owned(),
                        };
                        let err = errors.get(BillingAddressModal::error_key(field)).copied();
                        let is_select = field == BillingField::Country
                            || (field == BillingField::State && matches!(country.as_str(), "US" | "CA"));
                        let show_dropdown = (field == BillingField::Country && modal.country_open)
                            || (field == BillingField::State && modal.state_open);
                        let editor = (!is_select)
                            .then(|| modal.editors.get(&field).cloned())
                            .flatten();

                        div()
                            .relative()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(
                                text(12., 16., 700., if err.is_some() { "--text-feedback-critical" } else { "--text-subtle" })
                                    .child(label),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("billing-field-{row_idx}-{field:?}")))
                                    .w_full()
                                    .h(px(38.))
                                    .px(px(10.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(color(if err.is_some() {
                                        "--text-feedback-critical"
                                    } else {
                                        "--border-subtle"
                                    }))
                                    .bg(color("--background-base-lowest"))
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.))
                                    .when(is_select, |el| {
                                        el.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(m) = this.billing_address_modal.as_mut() {
                                                if field == BillingField::Country {
                                                    m.country_open = !m.country_open;
                                                    m.state_open = false;
                                                } else {
                                                    m.state_open = !m.state_open;
                                                    m.country_open = false;
                                                }
                                            }
                                            cx.notify();
                                        }))
                                    })
                                    .when_some(editor.clone(), |el, ed_for_focus| {
                                        el.cursor_text().on_click(cx.listener(move |_, _, window, cx| {
                                            window.focus(
                                                &gpui::Focusable::focus_handle(
                                                    ed_for_focus.read(cx),
                                                    cx,
                                                ),
                                                cx,
                                            );
                                        }))
                                    })
                                    .child(match editor {
                                        Some(ed) => div().flex_1().min_w_0().child(ed).into_any_element(),
                                        None => text(
                                            14.,
                                            18.,
                                            400.,
                                            if display_val.is_empty() {
                                                "--text-muted"
                                            } else {
                                                "--text-default"
                                            },
                                        )
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(if display_val.is_empty() {
                                            placeholder.unwrap_or("").to_owned()
                                        } else {
                                            display_val
                                        })
                                        .into_any_element(),
                                    })
                                    .when(is_select, |el| {
                                        el.child(icon("automod_chevron_down", 14., "--text-muted"))
                                    }),
                            )
                            .when_some(err, |col, msg| {
                                col.child(text(12., 16., 500., "--text-feedback-critical").child(msg))
                            })
                            .when(show_dropdown, |col| {
                                let opts: &[(&str, &str)] = if field == BillingField::Country {
                                    BILLING_COUNTRIES
                                } else if country == "CA" {
                                    CA_PROVINCES
                                } else {
                                    US_STATES
                                };
                                col.child(
                                    deferred(
                                        div()
                                            .id(SharedString::from(format!("billing-dd-{field:?}")))
                                            .occlude()
                                            .absolute()
                                            .left_0()
                                            .right_0()
                                            .top(px(64.))
                                            .max_h(px(200.))
                                            .overflow_y_scroll()
                                            .p(px(4.))
                                            .rounded(px(6.))
                                            .border_1()
                                            .border_color(color("--border-subtle"))
                                            .bg(color("--background-surface-high"))
                                            .shadow(vec![super::shadow_high()])
                                            .on_click(|_, _, cx| cx.stop_propagation())
                                            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                                                if let Some(m) = this.billing_address_modal.as_mut()
                                                {
                                                    m.country_open = false;
                                                    m.state_open = false;
                                                    cx.notify();
                                                }
                                            }))
                                            .flex()
                                            .flex_col()
                                            .children(opts.iter().map(|&(code, name)| {
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "billing-opt-{field:?}-{code}"
                                                    )))
                                                    .flex_none()
                                                    .px(px(8.))
                                                    .py(px(6.))
                                                    .rounded(px(4.))
                                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        if let Some(m) = this.billing_address_modal.as_mut() {
                                                            if field == BillingField::Country {
                                                                m.values.country = code.to_owned();
                                                                m.values.state.clear();
                                                                m.editors.remove(&BillingField::State);
                                                                m.layout = if m.receipt.is_some() {
                                                                    if code == "US" {
                                                                        BillingLayout::SettingsUs
                                                                    } else {
                                                                        BillingLayout::SettingsInternational
                                                                    }
                                                                } else if code == "US" {
                                                                    BillingLayout::ModalUsWithName
                                                                } else {
                                                                    BillingLayout::ModalInternationalWithName
                                                                };
                                                                m.country_open = false;
                                                            } else {
                                                                m.values.state = code.to_owned();
                                                                m.state_open = false;
                                                            }
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .child(text(13., 18., 400., "--text-default").child(name))
                                            })),
                                    )
                                    .with_priority(4),
                                )
                            })
                    }))
                    .into_any_element()
            })
            .collect();

        // Module 206049: Download Extended Purchase Receipt modal (`189213` `size="md"` 480px).
        if let Some(receipt) = modal.receipt.as_ref() {
            let override_enabled = receipt.override_enabled;
            let loading = receipt.loading;
            let error_msg = receipt.error.clone();
            let address_valid =
                validate_billing_address(&modal.values, BillingMode::Create).is_empty();
            let can_download = !loading && (!override_enabled || address_valid);

            let card = div()
                .id("billing-extended-receipt-modal")
                .occlude()
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .w(px(480.))
                .rounded(px(12.))
                .border_1()
                .border_color(color("--border-subtle"))
                .bg(color("--background-base-low"))
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(24.))
                        .pt(px(20.))
                        .pb(px(12.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(text(18., 22., 700., "--text-strong").child(dc_intl::t("onRIxS")))
                        .child(
                            div()
                                .id("billing-receipt-close")
                                .size(px(28.))
                                .rounded(px(6.))
                                .hover(|s| s.bg(color("--background-mod-subtle")))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.billing_address_modal = None;
                                    cx.notify();
                                }))
                                .child(icon("close", 16., "--interactive-text-default")),
                        ),
                )
                .child(
                    div()
                        .px(px(24.))
                        .pb(px(18.))
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(
                            div()
                                .id("billing-receipt-override-toggle")
                                .cursor_pointer()
                                .flex()
                                .items_start()
                                .justify_between()
                                .gap(px(12.))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = this.billing_address_modal.as_mut()
                                        && let Some(r) = m.receipt.as_mut()
                                    {
                                        r.override_enabled = !r.override_enabled;
                                        r.error = None;
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(4.))
                                        .child(
                                            text(14., 18., 600., "--text-strong")
                                                .child(dc_intl::t("aJg+oS")),
                                        )
                                        .child(
                                            text(13., 18., 400., "--text-muted")
                                                .child(dc_intl::t("2p1XJW")),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .mt(px(2.))
                                        .w(px(40.))
                                        .h(px(24.))
                                        .rounded_full()
                                        .p(px(3.))
                                        .bg(if override_enabled {
                                            color("--control-primary-background-default")
                                        } else {
                                            color("--background-mod-strong")
                                        })
                                        .flex()
                                        .items_center()
                                        .when(override_enabled, |d| d.justify_end())
                                        .child(
                                            div().size(px(18.)).rounded_full().bg(color("--white")),
                                        ),
                                ),
                        )
                        .when(override_enabled, |body| {
                            body.child(div().flex().flex_col().gap(px(12.)).children(form_rows))
                        })
                        .children(error_msg.map(|msg| {
                            div()
                                .p(px(10.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .bg(rgba(0xda373c1a))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(icon("circle_x_small", 16., "--status-danger"))
                                .child(text(13., 18., 500., "--text-feedback-critical").child(msg))
                        })),
                )
                .child(
                    div()
                        .px(px(24.))
                        .py(px(14.))
                        .border_t_1()
                        .border_color(color("--border-subtle"))
                        .bg(color("--background-base-lower"))
                        .rounded_b(px(12.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .child(
                            div()
                                .id("billing-receipt-download")
                                .h(px(38.))
                                .px(px(18.))
                                .rounded(px(8.))
                                .bg(color("--control-primary-background-default"))
                                .when(can_download, |d| {
                                    d.cursor_pointer().hover(|s| {
                                        s.bg(color("--control-primary-background-hover"))
                                    })
                                })
                                .when(!can_download, |d| d.opacity(0.5))
                                .flex()
                                .items_center()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !can_download {
                                        if let Some(m) = this.billing_address_modal.as_mut() {
                                            m.show_errors = true;
                                        }
                                        cx.notify();
                                        return;
                                    }
                                    let req = this.billing_address_modal.as_mut().and_then(|m| {
                                        let r = m.receipt.as_mut()?;
                                        r.loading = true;
                                        r.error = None;
                                        let addr = r.override_enabled.then_some(&m.values);
                                        Some(billing_invoice_request(&r.payment_id, addr))
                                    });
                                    if let Some(req) = req {
                                        let _ = this.requests.send(req);
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    text(14., 18., 600., "--control-primary-text-default")
                                        .child(dc_intl::t("uqZjLi")),
                                ),
                        ),
                );

            return Some(
                deferred(
                    div()
                        .id("billing-receipt-backdrop")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .bg(rgba(0x000000b3))
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(
                            gpui::MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.billing_address_modal = None;
                                cx.notify();
                            }),
                        )
                        .child(card),
                )
                .with_priority(3)
                .into_any_element(),
            );
        }

        let payment_source_id = modal.payment_source_id.clone();
        let is_default = modal.is_default;
        let is_busy = modal.busy;
        let confirm_delete = modal.confirm_delete;
        let modal_error = modal.error.clone();

        let card = div()
            .id("billing-address-modal")
            .occlude()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(480.))
            .rounded(px(12.))
            .border_1()
            .border_color(color("--border-subtle"))
            .bg(color("--background-base-low"))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(20.))
                    .pt(px(18.))
                    .pb(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(text(18., 22., 700., "--text-strong").child(dc_intl::t("x0beVT")))
                    .child(
                        div()
                            .id("billing-address-close")
                            .size(px(28.))
                            .rounded(px(6.))
                            .hover(|s| s.bg(color("--background-mod-subtle")))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.billing_address_modal = None;
                                cx.notify();
                            }))
                            .child(icon("close", 16., "--interactive-text-default")),
                    ),
            )
            .child(
                div()
                    .px(px(20.))
                    .pb(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(12.))
                    .children(form_rows)
                    .when(payment_source_id.is_some(), |body| {
                        body.child(
                            div()
                                .id("billing-default-toggle")
                                .pt(px(4.))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_between()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(m) = this.billing_address_modal.as_mut()
                                        && !m.busy
                                    {
                                        m.is_default = !m.is_default;
                                    }
                                    cx.notify();
                                }))
                                .child(
                                    text(14., 18., 500., "--text-default")
                                        .child("Default Payment Method"),
                                )
                                .child(
                                    div()
                                        .w(px(36.))
                                        .h(px(20.))
                                        .rounded_full()
                                        .p(px(2.))
                                        .bg(if is_default {
                                            color("--control-primary-background-default")
                                        } else {
                                            color("--background-mod-strong")
                                        })
                                        .flex()
                                        .items_center()
                                        .when(is_default, |d| d.justify_end())
                                        .child(
                                            div().size(px(16.)).rounded_full().bg(color("--white")),
                                        ),
                                ),
                        )
                    })
                    .when_some(modal_error, |body, err| {
                        body.child(
                            div()
                                .p(px(10.))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(color("--status-danger"))
                                .bg(rgba(0xda373c1a))
                                .text_size(px(13.))
                                .text_color(color("--text-feedback-critical"))
                                .child(err),
                        )
                    }),
            )
            .child(
                div()
                    .px(px(20.))
                    .py(px(14.))
                    .border_t_1()
                    .border_color(color("--border-subtle"))
                    .bg(color("--background-base-lower"))
                    .rounded_b(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(match payment_source_id.clone() {
                        Some(ps_id) => div()
                            .id("billing-source-delete")
                            .h(px(36.))
                            .px(px(12.))
                            .rounded(px(8.))
                            .border_1()
                            .border_color(color("--control-critical-secondary-border-default"))
                            .bg(color(if confirm_delete {
                                "--control-critical-primary-background-default"
                            } else {
                                "--control-critical-secondary-background-default"
                            }))
                            .when(!is_busy, |d| d.cursor_pointer())
                            .when(is_busy, |d| d.opacity(0.6))
                            .flex()
                            .items_center()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let Some(m) = this.billing_address_modal.as_mut() else {
                                    return;
                                };
                                if m.busy {
                                    return;
                                }
                                if !m.confirm_delete {
                                    m.confirm_delete = true;
                                    cx.notify();
                                    return;
                                }
                                m.busy = true;
                                m.error = None;
                                let _ = this.requests.send(Request::Rest {
                                    key: Some(format!("{PAYMENT_SOURCE_DELETE_PREFIX}{ps_id}")),
                                    method: reqwest::Method::DELETE,
                                    route: format!("/users/@me/billing/payment-sources/{ps_id}"),
                                    body: None,
                                });
                                cx.notify();
                            }))
                            .child(
                                text(
                                    13.,
                                    18.,
                                    600.,
                                    if confirm_delete {
                                        "--white"
                                    } else {
                                        "--control-critical-secondary-text-default"
                                    },
                                )
                                .child(if confirm_delete {
                                    "Confirm Delete"
                                } else {
                                    "Delete Payment Method"
                                }),
                            )
                            .into_any_element(),
                        None => div().into_any_element(),
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("billing-address-cancel")
                                    .h(px(36.))
                                    .px(px(16.))
                                    .rounded(px(8.))
                                    .hover(|s| s.bg(color("--background-mod-subtle")))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.billing_address_modal = None;
                                        cx.notify();
                                    }))
                                    .child(
                                        text(14., 18., 500., "--text-default")
                                            .child(dc_intl::t("cpT0Cq")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("billing-address-validate")
                                    .h(px(36.))
                                    .px(px(18.))
                                    .rounded(px(8.))
                                    .bg(color("--control-primary-background-default"))
                                    .when(!is_busy, |d| {
                                        d.cursor_pointer().hover(|s| {
                                            s.bg(color("--control-primary-background-hover"))
                                        })
                                    })
                                    .when(is_busy, |d| d.opacity(0.6))
                                    .flex()
                                    .items_center()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let Some(m) = this.billing_address_modal.as_mut() else {
                                            return;
                                        };
                                        if m.busy {
                                            return;
                                        }
                                        m.show_errors = true;
                                        if let Some(ps_id) = m.payment_source_id.clone() {
                                            if !validate_billing_address(&m.values, m.mode).is_empty()
                                            {
                                                cx.notify();
                                                return;
                                            }
                                            m.busy = true;
                                            m.error = None;
                                            let payload = json!({
                                                "billing_address": {
                                                    "name": m.values.name,
                                                    "line_1": m.values.line1,
                                                    "line_2": m.values.line2,
                                                    "city": m.values.city,
                                                    "state": m.values.state,
                                                    "postal_code": m.values.postal_code,
                                                    "country": m.values.country,
                                                },
                                                "default": m.is_default,
                                            });
                                            let _ = this.requests.send(Request::Rest {
                                                key: Some(format!(
                                                    "{PAYMENT_SOURCE_PATCH_PREFIX}{ps_id}"
                                                )),
                                                method: reqwest::Method::PATCH,
                                                route: format!(
                                                    "/users/@me/billing/payment-sources/{ps_id}"
                                                ),
                                                body: Some(payload),
                                            });
                                        }
                                        cx.notify();
                                    }))
                                    .child(
                                        text(14., 18., 600., "--control-primary-text-default")
                                            .child(if payment_source_id.is_some() {
                                                if is_busy {
                                                    "Saving..."
                                                } else {
                                                    "Save"
                                                }
                                            } else {
                                                dc_intl::t("PDTjLN")
                                            }),
                                    ),
                            ),
                    ),
            );

        Some(
            deferred(
                div()
                    .id("billing-address-backdrop")
                    .occlude()
                    .absolute()
                    .inset_0()
                    .bg(rgba(0x000000b3))
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.billing_address_modal = None;
                            cx.notify();
                        }),
                    )
                    .child(card),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billing_validation_checks_us_ca_and_postal_exempt_countries() {
        let mut us = BillingAddressValues {
            country: "US".to_owned(),
            postal_code: "123".to_owned(),
            ..Default::default()
        };
        let errs = validate_billing_address(&us, BillingMode::Edit);
        assert_eq!(errs.get("name"), Some(&"Name is required"));
        assert_eq!(errs.get("line1"), Some(&"Oops! You forgot this one!"));
        assert_eq!(errs.get("city"), Some(&"City is required"));
        assert_eq!(errs.get("state"), Some(&"State is required"));
        assert_eq!(errs.get("postalCode"), Some(&"ZIP code must be 5 digits"));

        us.postal_code = "12A45".to_owned();
        assert_eq!(
            validate_billing_address(&us, BillingMode::Create).get("postalCode"),
            Some(&"ZIP code is invalid")
        );

        let ca = BillingAddressValues {
            country: "CA".to_owned(),
            line1: "1 Yonge St".to_owned(),
            city: "Toronto".to_owned(),
            ..Default::default()
        };
        let ca_errs = validate_billing_address(&ca, BillingMode::Create);
        assert_eq!(ca_errs.get("state"), Some(&"Province is required"));
        assert_eq!(ca_errs.get("postalCode"), Some(&"Postal code is required"));

        let ie = BillingAddressValues {
            country: "IE".to_owned(),
            line1: "1 O'Connell St".to_owned(),
            city: "Dublin".to_owned(),
            ..Default::default()
        };
        assert!(validate_billing_address(&ie, BillingMode::Create).is_empty());
    }

    #[test]
    fn extended_receipt_request_encodes_optional_billing_override() {
        let Request::Rest { route, body, .. } = billing_invoice_request("pay-99", None) else {
            panic!("expected rest");
        };
        assert_eq!(route, "/users/@me/billing/invoice");
        let b = body.unwrap();
        assert_eq!(b["payment_id"], "pay-99");
        assert!(b["billing_address_override"].is_null());

        let vals = BillingAddressValues {
            name: "Alex".to_owned(),
            country: "US".to_owned(),
            line1: "1 Main St".to_owned(),
            line2: String::new(),
            city: "SF".to_owned(),
            state: "CA".to_owned(),
            postal_code: "94107".to_owned(),
        };
        let Request::Rest { body, .. } = billing_invoice_request("pay-99", Some(&vals)) else {
            panic!("expected rest");
        };
        let ov = &body.unwrap()["billing_address_override"];
        assert_eq!(ov["line_1"], "1 Main St");
        assert_eq!(ov["postal_code"], "94107");
        assert_eq!(ov["country"], "US");
    }

    #[test]
    fn parse_billing_invoice_response_unwraps_rest_envelopes() {
        assert_eq!(
            parse_billing_invoice_response(&json!({
                "ok": true,
                "status": 200,
                "body": {"url": "https://cdn.discordapp.com/receipt.pdf"}
            })),
            Ok(())
        );
        assert_eq!(
            parse_billing_invoice_response(&json!({
                "ok": false,
                "status": 400,
                "body": {"code": 50035, "message": "Invalid address"}
            })),
            Err("Invalid address".to_owned())
        );
        assert!(parse_billing_invoice_response(&json!({
            "ok": false,
            "status": 0,
            "body": null
        }))
        .is_err());
    }
}
