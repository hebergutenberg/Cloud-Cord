//! Switch Accounts: the accounts this device knows (`MultiAccountStore`, module 274303), the "Switch Accounts" list of
//! the avatar popout, the Manage Accounts dialog with its "..." menu, the Add Account dialog, and the switch itself
//! (`MultiAccountSwitchStore`, module 376463; the toast of module 12489). Geometry comes from
//! `design/dom/rail/account*.json`.
//!
//! The list (id, name, avatar hash, token status) lives in the local storage like the official store's `users`; the
//! tokens never do: each sits in the credential store under `account_entry(id)`, and the shell moves them.

use super::{Root, avatar_source, color, icon, modal};
use dc_state::User;
use gpui::{
    AnyElement, Context, FontWeight, IntoElement, MouseDownEvent, SharedString, anchored, deferred,
    div, img, prelude::*, px,
};
use serde_json::{Value, json};

/// The store keeps at most five accounts (`splice(5)` in `CONNECTION_OPEN`); the one that would be sixth is dropped
/// with its token.
pub(super) const MAX_ACCOUNTS: usize = 5;
/// Distance from the viewport bottom to the "Switch Accounts" row's top edge in the account popout:
/// card `.bottom(72)` + card `.p(2)` + inner `.pb(4)` + body `.pb(18)` + group `.p(8)` + row `.h(32)`.
const SUBMENU_ROW_TOP_FROM_BOTTOM: f32 = 136.;
/// Extra height below "Switch Accounts" when Developer Mode adds the separator (17px) + "Copy User ID" (32px).
const COPY_ID_ROW_EXTRA: f32 = 49.;
const STORAGE_KEY: &str = "MultiAccountStore";

/// `Popout` (module 265872) aligns the Switch Accounts submenu's top with the "Switch Accounts" row,
/// and `nudgeTopAlignment` (module 623646) shifts it up so its bottom stays at least 12px above the viewport bottom.
fn accounts_submenu_top(viewport_height: f32, account_count: usize, has_copy_id: bool) -> f32 {
    let height = 109. + 40. * account_count.saturating_sub(1) as f32;
    let row_top = viewport_height
        - (SUBMENU_ROW_TOP_FROM_BOTTOM + if has_copy_id { COPY_ID_ROW_EXTRA } else { 0. });
    row_top.min(viewport_height - 12. - height).max(12.)
}

/// One entry of `MultiAccountStore.users`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Account {
    pub id: u64,
    pub username: String,
    pub avatar: Option<String>,
    pub discriminator: String,
    /// `tokenStatus`: 0 invalid, 1 validating, 2 valid.
    pub status: u8,
}

impl Account {
    /// The account as a user, for the avatar picture.
    fn user(&self) -> User {
        User {
            id: self.id,
            username: self.username.clone(),
            avatar: self.avatar.clone(),
            discriminator: self.discriminator.clone(),
            ..User::default()
        }
    }
}

#[derive(Default)]
pub(super) struct Accounts {
    pub users: Vec<Account>,
}

impl Accounts {
    pub(super) fn from_json(value: &Value) -> Self {
        let users = value["users"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|user| {
                Some(Account {
                    id: user["id"].as_str()?.parse().ok()?,
                    username: user["username"].as_str()?.to_owned(),
                    avatar: user["avatar"].as_str().map(str::to_owned),
                    discriminator: user["discriminator"].as_str().unwrap_or("0").to_owned(),
                    status: user["tokenStatus"].as_u64().unwrap_or(2) as u8,
                })
            })
            .collect();
        Self { users }
    }

    pub(super) fn to_json(&self) -> Value {
        json!({
            "users": self.users.iter().map(|account| json!({
                "id": account.id.to_string(),
                "avatar": account.avatar,
                "username": account.username,
                "discriminator": account.discriminator,
                "tokenStatus": account.status,
            })).collect::<Vec<_>>(),
        })
    }

    /// `CONNECTION_OPEN`: the signed in user is added at the end or refreshed in place; past five, the tail goes and
    /// its ids are returned so their tokens can be forgotten.
    pub(super) fn seen(&mut self, user: &User) -> Vec<u64> {
        let entry = Account {
            id: user.id,
            username: user.username.clone(),
            avatar: user.avatar.clone(),
            discriminator: user.discriminator.clone(),
            status: 2,
        };
        match self.users.iter_mut().find(|account| account.id == user.id) {
            Some(existing) => *existing = entry,
            None => self.users.push(entry),
        }
        // Five, or what the UnlimitedAccounts plugin allows.
        let most = super::plugin_hooks::max_accounts();
        if self.users.len() > most {
            self.users
                .split_off(most)
                .into_iter()
                .map(|account| account.id)
                .collect()
        } else {
            Vec::new()
        }
    }

    /// `MULTI_ACCOUNT_REMOVE_ACCOUNT`.
    pub(super) fn remove(&mut self, id: u64) {
        self.users.retain(|account| account.id != id);
    }

    /// Updates cached switcher rows when fresher user metadata is present in `users`.
    pub(super) fn sync_known_users(
        &mut self,
        users: &dc_state::users::Users,
    ) -> bool {
        let mut changed = false;
        for account in &mut self.users {
            if let Some(known) = users.get(&account.id)
                && (account.username != known.username
                    || account.avatar != known.avatar
                    || account.discriminator != known.discriminator)
            {
                account.username = known.username.clone();
                account.avatar = known.avatar.clone();
                account.discriminator = known.discriminator.clone();
                changed = true;
            }
        }
        changed
    }
}

fn account_user_from(account: &Account, current: Option<&User>, known: Option<&User>) -> User {
    if let Some(current) = current
        && current.id == account.id
    {
        return current.clone();
    }
    if let Some(known) = known {
        return known.clone();
    }
    account.user()
}

fn fallback_default_avatar_source(user: &User) -> Option<(String, String)> {
    user.avatar.as_ref()?;
    let mut fallback = user.clone();
    fallback.avatar = None;
    Some(avatar_source(&fallback))
}

/// The open dialogs of the switcher.
#[derive(Default)]
pub(super) struct State {
    pub accounts: Accounts,
    loaded: bool,
    /// The user whose entry was last handed to the shell, so each session announces itself once.
    announced: Option<u64>,
    /// A switch was made: the toast shows once the new session knows its user.
    pub switched: bool,
    pub manage: bool,
    /// The "..." menu of an account card: the account and where it opened.
    pub more: Option<(u64, gpui::Point<gpui::Pixels>)>,
    pub add: Option<AddAccount>,
}

/// The Add Account dialog (module 365225): the login form with `isMultiAccount`. The form itself is a login screen
/// the shell makes for it (`RootEvent::AddAccount`), which signs in with the auth controller and, on success, switches
/// to the new account (`switchAccountToken`).
pub(super) struct AddAccount {
    pub login: Option<gpui::Entity<super::login::LoginView>>,
}

impl Root {
    fn account_user(&self, account: &Account) -> User {
        account_user_from(
            account,
            self.stores.current_user.as_ref(),
            self.stores.users.get(&account.id),
        )
    }

    fn prefetch_account_avatars(&mut self) {
        let pending: Vec<(String, String)> = self
            .account_switcher
            .accounts
            .users
            .iter()
            .flat_map(|account| {
                let user = self.account_user(account);
                let (key, url) = avatar_source(&user);
                let mut list = Vec::new();
                if !self.images.contains_key(&key) && !self.requested.contains(&key) {
                    list.push((key.clone(), url));
                }
                if self.image_has_failed(&key)
                    && let Some((fb_key, fb_url)) = fallback_default_avatar_source(&user)
                    && !self.images.contains_key(&fb_key)
                    && !self.requested.contains(&fb_key)
                {
                    list.push((fb_key, fb_url));
                }
                list
            })
            .collect();
        for (key, url) in pending {
            self.request_image(key, url);
        }
    }

    pub(super) fn want_account_avatars(&self, cx: &mut Context<Self>) {
        for account in &self.account_switcher.accounts.users {
            let user = self.account_user(account);
            let (key, url) = avatar_source(&user);
            if !self.images.contains_key(&key) {
                self.want_image(key.clone(), url, cx);
                if self.image_has_failed(&key)
                    && let Some((fb_key, fb_url)) = fallback_default_avatar_source(&user)
                    && !self.images.contains_key(&fb_key)
                {
                    self.want_image(fb_key, fb_url, cx);
                }
            }
        }
    }

    /// Once a frame: the account list is read, and the signed in user is entered into it.
    pub(super) fn accounts_frame(&mut self, cx: &mut Context<Self>) {
        if !self.account_switcher.loaded {
            self.account_switcher.loaded = true;
            if let Some(value) = crate::storage::get(STORAGE_KEY) {
                self.account_switcher.accounts = Accounts::from_json(&value);
            }
        }
        if self
            .account_switcher
            .accounts
            .sync_known_users(&self.stores.users)
        {
            crate::storage::set(STORAGE_KEY, self.account_switcher.accounts.to_json());
        }
        let Some(user) = self.stores.current_user.clone() else {
            self.prefetch_account_avatars();
            return;
        };
        if self.account_switcher.accounts.users.iter().any(|account| {
            account.id == user.id
                && account.username == user.username
                && account.avatar == user.avatar
                && account.status == 2
        }) && self.account_switcher.announced == Some(user.id)
        {
            self.prefetch_account_avatars();
            return;
        }
        let dropped = self.account_switcher.accounts.seen(&user);
        crate::storage::set(STORAGE_KEY, self.account_switcher.accounts.to_json());
        self.prefetch_account_avatars();
        if self.account_switcher.announced != Some(user.id) {
            self.account_switcher.announced = Some(user.id);
            cx.emit(super::logout::RootEvent::AccountSeen(user.id));
        }
        for id in dropped {
            cx.emit(super::logout::RootEvent::AccountRemoved(id));
        }
        if std::mem::take(&mut self.account_switcher.switched) {
            self.put_app_toast(
                dc_intl::format("wx7O3L", &[("username", user.username.clone().into())]),
                true,
                cx,
            );
        }
    }

    /// The shell reconnected with another account's token: the toast shows once that session knows its user.
    pub fn announce_switch(&mut self) {
        self.account_switcher.switched = true;
    }

    /// `onSwitchError`: the stored token did not open a session.
    pub fn switch_failed(&mut self, cx: &mut Context<Self>) {
        self.put_app_toast(dc_intl::tr("Switch failed, sorry :(").to_owned(), false, cx);
    }

    /// A tap on an account of the list: the shell reconnects with its token. The active account does nothing.
    pub(super) fn switch_account(&mut self, id: u64, cx: &mut Context<Self>) {
        self.account_switcher.manage = false;
        self.status_popout = None;
        if self.stores.current_user.as_ref().map(|user| user.id) == Some(id) {
            cx.notify();
            return;
        }
        cx.emit(super::logout::RootEvent::SwitchAccount(id));
        cx.notify();
    }

    /// The avatar of an account in a row: the picture when it is loaded, else the default avatar if the custom one
    /// failed, or the plain blurple disc while loading.
    fn account_avatar(&self, account: &Account, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let user = self.account_user(account);
        let (key, url) = avatar_source(&user);
        let mut picture = self.images.get(&key).cloned();
        if picture.is_none() {
            if !self.requested.contains(&key) {
                self.want_image(key.clone(), url, cx);
            }
            if self.image_has_failed(&key)
                && let Some((fb_key, fb_url)) = fallback_default_avatar_source(&user)
            {
                picture = self.images.get(&fb_key).cloned();
                if picture.is_none() && !self.requested.contains(&fb_key) {
                    self.want_image(fb_key, fb_url, cx);
                }
            }
        }
        div()
            .size(px(size))
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .bg(color("--brand-500"))
            .children(picture.map(|picture| img(picture).size(px(size)).rounded_full()))
            .into_any_element()
    }

    /// The list of the Switch Accounts submenu: a row per account (the signed in one marked), then Manage Accounts.
    /// 220 wide at the popout's right edge (capture: left 296, top 589 of an account row of 40, a rule, a row of 34).
    pub(super) fn accounts_submenu_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        let mut rows: Vec<AnyElement> = Vec::new();
        for account in &self.account_switcher.accounts.users {
            let id = account.id;
            rows.push(
                div()
                    .id(SharedString::from(format!("account-row-{id}")))
                    .h(px(40.))
                    .flex_none()
                    .p(px(8.))
                    .rounded(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .text_color(color("--text-default"))
                    .hover(|style| {
                        style
                            .bg(color("--interactive-background-hover"))
                            .rounded(px(4.))
                    })
                    .child(self.account_avatar(account, 24., cx))
                    .child({
                        let hide_private = self.streamer_hides_personal();
                        let (shown, concealed) = match super::settings::streamer::concealed_tag(
                            &account.username,
                            &account.discriminator,
                            hide_private,
                        ) {
                            Some(tag) => (tag, true),
                            None => (account.username.clone(), false),
                        };
                        self.streamer_tip(
                            format!("switch-account-streamer-{id}"),
                            concealed,
                            div().child(shown),
                            cx,
                        )
                    })
                    .when(me == Some(id), |this| {
                        this.child(
                            div()
                                .size(px(18.))
                                .flex_none()
                                .rounded_full()
                                .bg(color("--brand-500"))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon("checkmark_large", 12., "--white")),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.switch_account(id, cx)))
                    .into_any_element(),
            );
        }
        rows.push(
            div()
                .my(px(8.))
                .h(px(1.))
                .flex_none()
                .bg(color("--border-subtle"))
                .into_any_element(),
        );
        rows.push(
            div()
                .id("account-manage")
                .h(px(34.))
                .flex_none()
                .p(px(8.))
                .rounded(px(2.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(14.))
                .line_height(px(18.))
                .font_weight(FontWeight(500.))
                .text_color(color("--text-strong"))
                .hover(|style| {
                    style
                        .bg(color("--interactive-background-hover"))
                        .rounded(px(4.))
                })
                .child(dc_intl::t!("WbFpq4"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.status_popout = None;
                    this.account_switcher.manage = true;
                    cx.notify();
                }))
                .into_any_element(),
        );
        let has_copy_id = self.developer_mode()
            && self
                .stores
                .current_user
                .as_ref()
                .is_some_and(|user| user.id != 0);
        let top = accounts_submenu_top(
            self.viewport.1,
            self.account_switcher.accounts.users.len(),
            has_copy_id,
        );
        div()
            .absolute()
            .size_full()
            .child(
                div()
                    .id("status-accounts")
                    .occlude()
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(gpui::MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(gpui::MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .absolute()
                    .left(px(296.))
                    .top(px(top))
                    .w(px(220.))
                    .p(px(8.))
                    .rounded(px(8.))
                    .bg(color("--background-surface-higher"))
                    .border_1()
                    .border_color(color("--border-subtle"))
                    .flex()
                    .flex_col()
                    .children(rows),
            )
            .into_any_element()
    }

    /// Manage Accounts (module 970573): a card per account with 1px separators, `seV8yt` ("Active account")
    /// under the signed in one, `tYX2ps` ("Please log in again.") + `DSN+hw` ("Log in") secondary button when
    /// `status == 0` (invalid token), `"Switch"` secondary button for valid inactive accounts, a `"..."` menu
    /// (`PdRCRg` "More Options" / `41qiDU` "Manage account") with `lSLMaU` ("Log out"), and Add an account in footer.
    pub(super) fn manage_accounts_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.account_switcher.manage {
            return None;
        }
        let me = self.stores.current_user.as_ref().map(|user| user.id);
        let hide_private = self.streamer_hides_personal();
        let mut cards: Vec<AnyElement> = Vec::new();
        for (idx, account) in self.account_switcher.accounts.users.iter().enumerate() {
            if idx > 0 {
                cards.push(
                    div()
                        .w_full()
                        .h(px(1.))
                        .bg(color("--border-subtle"))
                        .into_any_element(),
                );
            }
            let id = account.id;
            let active = me == Some(id);
            let invalid = !active && account.status == 0;
            let legacy_discrim = (!hide_private
                && !account.discriminator.is_empty()
                && account.discriminator != "0")
                .then(|| format!("#{}", account.discriminator));
            cards.push(
                div()
                    .id(SharedString::from(format!("manage-account-{id}")))
                    .h(px(64.))
                    .flex_none()
                    .px(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(self.account_avatar(account, 40., cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(2.))
                                    .child({
                                        let (shown, concealed) =
                                            match super::settings::streamer::concealed_tag(
                                                &account.username,
                                                &account.discriminator,
                                                hide_private,
                                            ) {
                                                Some(tag) => (tag, true),
                                                None => (account.username.clone(), false),
                                            };
                                        self.streamer_tip(
                                            format!("manage-account-streamer-{id}"),
                                            concealed,
                                            div()
                                                .text_size(px(16.))
                                                .line_height(px(20.))
                                                .font_weight(FontWeight(600.))
                                                .text_color(color("--text-strong"))
                                                .truncate()
                                                .child(shown),
                                            cx,
                                        )
                                    })
                                    .children(legacy_discrim.map(|disc| {
                                        div()
                                            .text_size(px(14.))
                                            .line_height(px(18.))
                                            .text_color(color("--text-default"))
                                            .child(disc)
                                    })),
                            )
                            .when(active, |this| {
                                this.child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-feedback-positive"))
                                        .child(dc_intl::t("seV8yt")),
                                )
                            })
                            .when(invalid, |this| {
                                this.child(
                                    div()
                                        .text_size(px(14.))
                                        .line_height(px(18.))
                                        .font_weight(FontWeight(600.))
                                        .text_color(color("--text-feedback-critical"))
                                        .child(dc_intl::t("tYX2ps")),
                                )
                            }),
                    )
                    .when(!active, |row| {
                        row.child(
                            div()
                                .id(SharedString::from(format!("manage-account-action-{id}")))
                                .h(px(32.))
                                .px(px(12.))
                                .rounded(px(8.))
                                .bg(color("--control-secondary-background-default"))
                                .hover(|s| s.bg(color("--control-secondary-background-hover")))
                                .border_1()
                                .border_color(color("--control-secondary-border-default"))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight(500.))
                                .text_color(color("--text-strong"))
                                .child(if invalid {
                                    dc_intl::t("DSN+hw")
                                } else {
                                    dc_intl::tr("Switch")
                                })
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if invalid {
                                        this.open_add_account(cx);
                                    } else {
                                        this.switch_account(id, cx);
                                    }
                                })),
                        )
                    })
                    .child(
                        self.with_tip(
                            format!("manage-more-tip-{id}"),
                            super::tooltip::Tip::text(
                                dc_intl::t("PdRCRg"),
                                super::tooltip::Side::Top,
                            ),
                            div()
                                .id(SharedString::from(format!("manage-more-{id}")))
                                .size(px(40.))
                                .flex_none()
                                .rounded(px(8.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|style| style.bg(color("--interactive-background-hover")))
                                .child(icon("more_horizontal", 20., "--icon-default"))
                                .on_mouse_down(
                                    gpui::MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                        this.account_switcher.more = Some((id, event.position));
                                        cx.stop_propagation();
                                        cx.notify();
                                    }),
                                ),
                            cx,
                        ),
                    )
                    .into_any_element(),
            );
        }
        let list = div()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(color("--interactive-background-hover"))
            .children(cards);
        let full =
            self.account_switcher.accounts.users.len() >= super::plugin_hooks::max_accounts();
        let spec = modal::Spec {
            id: "manage-accounts",
            title: dc_intl::tr("Manage Accounts").into(),
            subtitle: Some(
                div()
                    .child(dc_intl::tr("Switch accounts, sign in, sign out, go wild."))
                    .into_any_element(),
            ),
            body: Some(list.into_any_element()),
            buttons: vec![modal::button(
                "manage-accounts-add",
                dc_intl::tr("Add an account"),
                if full {
                    modal::Tone::PrimaryDisabled
                } else {
                    modal::Tone::Secondary
                },
                |this, _, cx| {
                    this.open_add_account(cx);
                },
            )],
            close: Box::new(|this, _, _| {
                this.account_switcher.manage = false;
                this.account_switcher.more = None;
            }),
        };
        Some(modal::render(spec, cx))
    }

    /// Add an account, or Log In on an account whose token expired: the list closes and the Add Account dialog opens;
    /// the shell makes its login screen.
    pub(super) fn open_add_account(&mut self, cx: &mut Context<Self>) {
        self.account_switcher.manage = false;
        self.account_switcher.add = Some(AddAccount { login: None });
        cx.emit(super::logout::RootEvent::AddAccount);
        cx.notify();
    }

    /// The login screen the shell made for the open Add Account dialog. A dialog closed before it came is left closed.
    pub fn set_add_account_login(
        &mut self,
        login: gpui::Entity<super::login::LoginView>,
        cx: &mut Context<Self>,
    ) {
        if let Some(add) = self.account_switcher.add.as_mut() {
            add.login = Some(login);
            cx.notify();
        }
    }

    /// Add Account (module 365225 `renderDefault`): the login form beside the QR code in a 680 wide dialog
    /// (`design/dom/rail/accounts-modal-add-login`), Back to the account list and Continue (`handleLogin`). While the
    /// Multi-Factor slide or a disabled account's notice is up (`renderMFA`, `renderDisabledAccount`), that step stands
    /// in for the dialog.
    pub(super) fn add_account_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let add = self.account_switcher.add.as_ref()?;
        let login = add.login.clone();
        if let Some(login) = login.as_ref().filter(|login| !login.read(cx).shows_form()) {
            let pose = super::motion::modal_pose("add-account-step");
            return Some(
                gpui::deferred(
                    div()
                        .id("add-account-step-layer")
                        .occlude()
                        .absolute()
                        .inset_0()
                        .bg(pose.dim(color("--background-scrim")))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(login.clone()),
                )
                .with_priority(1)
                .into_any_element(),
            );
        }
        let busy = login.as_ref().is_some_and(|login| login.read(cx).is_busy());
        // Until the shell's login screen arrives (the next frame), the body keeps its height in the capture
        // (`body_dvN-MP`, 322px in `accounts-modal-add-login`).
        let body = match login {
            Some(login) => login.into_any_element(),
            None => div().h(px(322.)).into_any_element(),
        };
        let back = div()
            .id("add-account-back")
            .cursor_pointer()
            .text_size(px(16.))
            .line_height(px(20.))
            .font_weight(FontWeight(500.))
            .text_color(color("--text-strong"))
            .child(dc_intl::tr("Back"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.account_switcher.add = None;
                this.account_switcher.manage = true;
                cx.notify();
            }));
        let spec = modal::Spec {
            id: "add-account",
            title: dc_intl::tr("Add Account").into(),
            subtitle: Some(
                div()
                    .child(dc_intl::tr("Logging in to another account will let you easily switch between accounts on this device."))
                    .into_any_element(),
            ),
            body: Some(body),
            buttons: vec![modal::button(
                "add-account-continue",
                dc_intl::tr("Continue"),
                if busy {
                    modal::Tone::PrimaryLoading
                } else {
                    modal::Tone::Primary
                },
                |this, _, cx| {
                    if let Some(login) = this
                        .account_switcher
                        .add
                        .as_ref()
                        .and_then(|add| add.login.clone())
                    {
                        login.update(cx, |login, cx| login.submit(cx));
                    }
                },
            )],
            close: Box::new(|this, _, _| {
                this.account_switcher.add = None;
            }),
        };
        Some(modal::render_pinned_with_input(
            spec,
            680.,
            104.,
            512.,
            back.into_any_element(),
            cx,
        ))
    }

    /// The "..." menu of a card (`manage-multi-account`, module 970573, `41qiDU` "Manage account"):
    /// `lSLMaU` ("Log out"). The active account goes through the Log Out confirmation; another one is
    /// signed out of this device (its stored token is forgotten).
    pub(super) fn account_more_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (id, at) = self.account_switcher.more?;
        let _aria_label = dc_intl::t("41qiDU");
        let frame = div()
            .id("account-more-menu")
            .occlude()
            .w(px(144.))
            .rounded(px(8.))
            .bg(color("--background-surface-higher"))
            .border_1()
            .border_color(color("--border-subtle"))
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.24),
                offset: gpui::point(px(0.), px(12.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .p(px(8.))
            .child(
                div()
                    .id("account-log-out")
                    .h(px(34.))
                    .p(px(8.))
                    .rounded(px(2.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(14.))
                    .line_height(px(18.))
                    .font_weight(FontWeight(500.))
                    .text_color(color("--text-feedback-critical"))
                    .whitespace_nowrap()
                    .hover(|style| {
                        style
                            .bg(color("--background-feedback-mod-critical"))
                            .rounded(px(4.))
                    })
                    .child(dc_intl::t("lSLMaU"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.account_switcher.more = None;
                        if this.stores.current_user.as_ref().map(|user| user.id) == Some(id) {
                            this.account_switcher.manage = false;
                            this.logout_confirm = true;
                        } else {
                            this.account_switcher.accounts.remove(id);
                            crate::storage::set(
                                STORAGE_KEY,
                                this.account_switcher.accounts.to_json(),
                            );
                            cx.emit(super::logout::RootEvent::AccountRemoved(id));
                        }
                        cx.notify();
                    })),
            );
        Some(
            deferred(
                anchored()
                    .anchor(gpui::Anchor::TopLeft)
                    .position(at)
                    .snap_to_window_with_margin(px(8.))
                    .child(super::keyboard::outside(
                        frame,
                        super::keyboard::Layer::AccountMenu,
                        cx,
                    )),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    /// Escape: the "..." menu first, then the dialogs. True when something closed.
    pub(super) fn account_switcher_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let closed = if self.account_switcher.more.take().is_some()
            || self.account_switcher.add.take().is_some()
        {
            true
        } else {
            std::mem::take(&mut self.account_switcher.manage)
        };
        if closed {
            cx.notify();
        }
        closed
    }

    pub(super) fn account_switcher_open(&self) -> bool {
        self.account_switcher.manage || self.account_switcher.add.is_some()
    }

    /// Capture only: put an account with no token into the list, or show the switch toast.
    #[cfg(feature = "capture")]
    pub(crate) fn script_accounts(&mut self, words: &[&str], cx: &mut Context<Self>) -> String {
        match words {
            ["fake", id, name] => {
                let Ok(id) = id.parse::<u64>() else {
                    return "usage: accounts fake <id> <name>".into();
                };
                let user = User {
                    id,
                    username: (*name).to_owned(),
                    discriminator: "0".into(),
                    ..User::default()
                };
                self.account_switcher.accounts.seen(&user);
                cx.notify();
                format!(
                    "accounts: {} listed",
                    self.account_switcher.accounts.users.len()
                )
            }
            ["expired", id, name] => {
                let Ok(id) = id.parse::<u64>() else {
                    return "usage: accounts expired <id> <name>".into();
                };
                let user = User {
                    id,
                    username: (*name).to_owned(),
                    discriminator: "0".into(),
                    ..User::default()
                };
                self.account_switcher.accounts.seen(&user);
                if let Some(acc) = self
                    .account_switcher
                    .accounts
                    .users
                    .iter_mut()
                    .find(|a| a.id == id)
                {
                    acc.status = 0;
                }
                self.account_switcher.manage = true;
                cx.notify();
                format!("accounts: expired {name} added & manage open")
            }
            ["add"] => {
                self.open_add_account(cx);
                "accounts: add open".into()
            }
            // `accounts add-state <state>`: the open Add Account dialog's login in one of the login screen's preview
            // states (`--login <state>`: mfa, disabled, deletion, captcha, ...), with no network.
            ["add-state", state] => match self
                .account_switcher
                .add
                .as_ref()
                .and_then(|add| add.login.clone())
            {
                Some(login) => {
                    login.update(cx, |login, cx| login.preview(state, cx));
                    cx.notify();
                    format!("accounts: add dialog in {state}")
                }
                None => "accounts: no add dialog".into(),
            },
            ["manage"] => {
                self.account_switcher.manage = true;
                cx.notify();
                "accounts: manage open".into()
            }
            ["toast", name] => {
                self.put_app_toast(format!("Switched to {name}"), true, cx);
                "accounts: toast".into()
            }
            ["switch", id] => match id.parse::<u64>() {
                Ok(id) => {
                    self.switch_account(id, cx);
                    format!(
                        "accounts: would connect with account {id} (the event is emitted; the harness has no shell to receive it)"
                    )
                }
                Err(_) => "usage: accounts switch <id>".into(),
            },
            _ => "usage: accounts fake|manage|add|add-state|toast|switch".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u64, name: &str) -> User {
        User {
            id,
            username: name.into(),
            discriminator: "0".into(),
            ..User::default()
        }
    }

    #[test]
    fn a_new_user_goes_last_and_a_known_one_is_refreshed_in_place() {
        let mut accounts = Accounts::default();
        assert!(accounts.seen(&user(1, "a")).is_empty());
        assert!(accounts.seen(&user(2, "b")).is_empty());
        assert!(accounts.seen(&user(1, "renamed")).is_empty());
        let names: Vec<&str> = accounts.users.iter().map(|a| a.username.as_str()).collect();
        assert_eq!(names, ["renamed", "b"]);
    }

    #[test]
    fn the_sixth_account_is_dropped_with_its_token() {
        let mut accounts = Accounts::default();
        for id in 1..=5 {
            assert!(accounts.seen(&user(id, "x")).is_empty());
        }
        assert_eq!(accounts.seen(&user(6, "x")), [6]);
        assert_eq!(accounts.users.len(), MAX_ACCOUNTS);
    }

    #[test]
    fn the_list_round_trips_through_the_storage_shape() {
        let mut accounts = Accounts::default();
        accounts.seen(&user(10, "one"));
        accounts.seen(&user(20, "two"));
        let back = Accounts::from_json(&accounts.to_json());
        assert_eq!(back.users, accounts.users);
        assert_eq!(accounts.to_json()["users"][0]["id"], "10");
        assert_eq!(accounts.to_json()["users"][0]["tokenStatus"], 2);
    }

    #[test]
    fn removing_an_account_keeps_the_others_in_order() {
        let mut accounts = Accounts::default();
        for id in [1, 2, 3] {
            accounts.seen(&user(id, "x"));
        }
        accounts.remove(2);
        let ids: Vec<u64> = accounts.users.iter().map(|a| a.id).collect();
        assert_eq!(ids, [1, 3]);
    }

    #[test]
    fn account_user_prefers_live_user_over_stale_stored_avatar() {
        let mut stale = user(42, "oldname");
        stale.avatar = Some("oldhash".into());
        let mut accounts = Accounts::default();
        accounts.seen(&stale);

        let mut known = user(42, "newname");
        known.avatar = Some("newhash".into());
        let resolved = account_user_from(&accounts.users[0], None, Some(&known));
        assert_eq!(resolved.username, "newname");
        assert_eq!(resolved.avatar.as_deref(), Some("newhash"));

        let mut current = user(42, "activename");
        current.avatar = Some("activehash".into());
        let resolved_current =
            account_user_from(&accounts.users[0], Some(&current), Some(&known));
        assert_eq!(resolved_current.username, "activename");
        assert_eq!(resolved_current.avatar.as_deref(), Some("activehash"));
    }

    #[test]
    fn sync_known_users_updates_avatar_and_username_in_place() {
        let mut stale = user(77, "oldname");
        stale.avatar = Some("oldhash".into());
        let mut accounts = Accounts::default();
        accounts.seen(&stale);

        let mut known = user(77, "freshname");
        known.avatar = Some("freshhash".into());
        known.discriminator = "1234".into();
        let mut map = std::collections::HashMap::new();
        map.insert(77u64, known);
        let map = dc_state::users::Users::from(map);

        assert!(accounts.sync_known_users(&map));
        assert_eq!(accounts.users[0].username, "freshname");
        assert_eq!(accounts.users[0].avatar.as_deref(), Some("freshhash"));
        assert_eq!(accounts.users[0].discriminator, "1234");
        assert!(!accounts.sync_known_users(&map));
    }

    #[test]
    fn avatar_source_fallback_uses_default_avatar_when_custom_hash_fails() {
        let mut u = user(99, "saintzep");
        u.avatar = Some("broken_hash".into());
        let (fb_key, fb_url) = fallback_default_avatar_source(&u).expect("has custom hash");
        assert!(fb_key.starts_with("avatar:default:"));
        assert!(fb_url.starts_with("https://cdn.discordapp.com/embed/avatars/"));

        let no_avatar = user(100, "plain");
        assert!(fallback_default_avatar_source(&no_avatar).is_none());
    }

    #[test]
    fn accounts_submenu_tracks_viewport_bottom_and_copy_id_row() {
        // At 1080p, the Switch Accounts row sits 136px from the bottom (944px), not stuck at 720p's 589px.
        let top_1080 = accounts_submenu_top(1080., 1, false);
        assert_eq!(top_1080, 1080. - SUBMENU_ROW_TOP_FROM_BOTTOM);

        // Developer mode adds the Copy User ID row + separator below Switch Accounts, lifting the row by 49px.
        let top_1080_dev = accounts_submenu_top(1080., 1, true);
        assert_eq!(
            top_1080_dev,
            1080. - SUBMENU_ROW_TOP_FROM_BOTTOM - COPY_ID_ROW_EXTRA
        );

        // With multiple accounts, nudgeTopAlignment keeps the bottom 12px above the viewport bottom
        // while still spanning the Switch Accounts row.
        let top_multi = accounts_submenu_top(1080., 4, false);
        let height_multi = 109. + 40. * 3.;
        assert_eq!(top_multi, 1080. - 12. - height_multi);
        assert!(top_multi <= 1080. - SUBMENU_ROW_TOP_FROM_BOTTOM);
        assert!(top_multi + height_multi >= 1080. - SUBMENU_ROW_TOP_FROM_BOTTOM + 32.);
    }
}
