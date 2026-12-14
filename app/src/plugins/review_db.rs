//! ReviewDB (`src/plugins/reviewDB/...`, GPL-3.0-or-later):
//! API URL builders, payload parsers, permission checks, and timestamp formatters for profile reviews.

use chrono::{DateTime, Local, Utc};
use dc_state::Id;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(crate) const API_URL: &str = "https://manti.vendicated.dev/api/reviewdb";
pub(crate) const OAUTH_CLIENT_ID: &str = "915703782174752809";
pub(crate) const OAUTH_REDIRECT_URI: &str = "https://manti.vendicated.dev/api/reviewdb/auth";
pub(crate) const REVIEWS_PER_PAGE: usize = 50;
pub(crate) const WARNING_FLAG: u32 = 0b0000_0010;
pub(crate) const RDB_ADMIN_USER_TYPE: i32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReviewKind {
    User,
    System,
    Staff,
    Other(i64),
}

impl ReviewKind {
    pub(crate) fn from_i64(v: i64) -> Self {
        match v {
            0 => Self::User,
            -1 => Self::System,
            1 => Self::Staff,
            x => Self::Other(x),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Badge {
    pub name: String,
    pub icon: String,
    pub description: String,
    pub redirect_url: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Sender {
    pub id: i64,
    pub discord_id: String,
    pub username: String,
    pub profile_photo: String,
    pub badges: Vec<Badge>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Review {
    pub id: i64,
    pub sender: Sender,
    pub comment: String,
    pub timestamp: i64,
    pub kind: ReviewKind,
    pub score: i64,
    pub user_vote: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ReviewsPage {
    pub message: String,
    pub reviews: Vec<Review>,
    pub has_next_page: bool,
    pub review_count: usize,
    pub has_opted_out: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CurrentUserInfo {
    pub id: i64,
    pub discord_id: String,
    pub username: String,
    pub user_type: i32,
    pub blocked_users: Vec<String>,
    pub warning_count: i64,
    pub last_review_id: Option<i64>,
    pub notification: Option<(i64, String, String)>,
}

pub(crate) fn oauth_exchange_url(code: &str) -> String {
    format!(
        "{OAUTH_REDIRECT_URI}?code={}&clientMod=cloudcord",
        super::encode_query_component(code)
    )
}

pub(crate) fn reviews_url(
    target_id: &str,
    show_warning: bool,
    offset: usize,
    limit: usize,
) -> String {
    let flags = if show_warning { 0 } else { WARNING_FLAG };
    let mut query = Vec::new();
    if flags != 0 {
        query.push(format!("flags={flags}"));
    }
    if offset > 0 {
        query.push(format!("offset={offset}"));
    }
    if limit > 0 {
        query.push(format!("limit={limit}"));
    }
    if query.is_empty() {
        format!("{API_URL}/users/{target_id}/reviews")
    } else {
        format!("{API_URL}/users/{target_id}/reviews?{}", query.join("&"))
    }
}

pub(crate) fn votes_url(target_id: &str) -> String {
    format!("{API_URL}/users/{target_id}/reviews/votes")
}

pub(crate) fn user_reviews_url(id: &str) -> String {
    format!("{API_URL}/users/{id}/reviews")
}

pub(crate) fn vote_url(review_id: i64) -> String {
    format!("{API_URL}/reviews/{review_id}/vote")
}

pub(crate) fn reports_url() -> String {
    format!("{API_URL}/reports")
}

pub(crate) fn blocks_url() -> String {
    format!("{API_URL}/blocks")
}

pub(crate) fn current_user_url() -> String {
    format!("{API_URL}/users")
}

pub(crate) fn read_notification_url(id: i64) -> String {
    format!("{API_URL}/notifications?id={id}")
}

pub(crate) fn parse_sender(v: &Value) -> Sender {
    let badges = v["badges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|b| {
            Some(Badge {
                name: b["name"].as_str()?.to_owned(),
                icon: b["icon"].as_str().unwrap_or_default().to_owned(),
                description: b["description"].as_str().unwrap_or_default().to_owned(),
                redirect_url: b["redirectURL"].as_str().map(str::to_owned),
            })
        })
        .collect();
    Sender {
        id: v["id"].as_i64().unwrap_or(0),
        discord_id: v["discordID"]
            .as_str()
            .or_else(|| v["discordId"].as_str())
            .unwrap_or_default()
            .to_owned(),
        username: v["username"].as_str().unwrap_or("Unknown").to_owned(),
        profile_photo: v["profilePhoto"].as_str().unwrap_or_default().to_owned(),
        badges,
    }
}

pub(crate) fn parse_reviews_page(v: &Value) -> ReviewsPage {
    let reviews = v["reviews"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            Some(Review {
                id: r["id"].as_i64().unwrap_or(0),
                sender: parse_sender(&r["sender"]),
                comment: r["comment"].as_str()?.to_owned(),
                timestamp: r["timestamp"].as_i64().unwrap_or(0),
                kind: ReviewKind::from_i64(r["type"].as_i64().unwrap_or(0)),
                score: r["score"].as_i64().unwrap_or(0),
                user_vote: None,
            })
        })
        .collect();
    ReviewsPage {
        message: v["message"].as_str().unwrap_or_default().to_owned(),
        reviews,
        has_next_page: v["hasNextPage"].as_bool().unwrap_or(false),
        review_count: v["reviewCount"].as_u64().unwrap_or(0) as usize,
        has_opted_out: v["hasOptedOut"].as_bool().unwrap_or(false),
    }
}

pub(crate) fn parse_votes(v: &Value) -> Vec<(i64, bool)> {
    v["votes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|item| Some((item["reviewID"].as_i64()?, item["isUpvote"].as_bool()?)))
        .collect()
}

pub(crate) fn parse_current_user(v: &Value) -> Option<CurrentUserInfo> {
    if !v.is_object() {
        return None;
    }
    let blocked_users = v["blockedUsers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|id| id.as_str().map(str::to_owned))
        .collect();
    let notification = v["notification"].as_object().and_then(|n| {
        Some((
            n.get("id")?.as_i64()?,
            n.get("title")?.as_str().unwrap_or("ReviewDB").to_owned(),
            n.get("content")?.as_str().unwrap_or_default().to_owned(),
        ))
    });
    Some(CurrentUserInfo {
        id: v["ID"].as_i64().or_else(|| v["id"].as_i64()).unwrap_or(0),
        discord_id: v["discordID"].as_str().unwrap_or_default().to_owned(),
        username: v["username"].as_str().unwrap_or_default().to_owned(),
        user_type: v["type"].as_i64().unwrap_or(0) as i32,
        blocked_users,
        warning_count: v["warningCount"].as_i64().unwrap_or(0),
        last_review_id: v["lastReviewID"].as_i64(),
        notification,
    })
}

pub(crate) fn can_delete_review(
    review: &Review,
    profile_id: Id,
    me_discord_id: Id,
    me_rdb: Option<&CurrentUserInfo>,
) -> bool {
    if review.kind == ReviewKind::System || review.id == 0 {
        return false;
    }
    let my_id = me_discord_id.to_string();
    let is_author = review.sender.discord_id == my_id;
    let is_profile_owner = profile_id == me_discord_id;
    let is_admin = me_rdb.is_some_and(|u| u.user_type == RDB_ADMIN_USER_TYPE);
    is_author || is_profile_owner || is_admin
}

pub(crate) fn can_block_author(review: &Review, profile_id: Id, me_discord_id: Id) -> bool {
    review.kind != ReviewKind::System
        && profile_id == me_discord_id
        && review.sender.discord_id != me_discord_id.to_string()
}

pub(crate) fn can_report_review(review: &Review, me_discord_id: Id) -> bool {
    review.kind != ReviewKind::System
        && review.id != 0
        && review.sender.discord_id != me_discord_id.to_string()
}

pub(crate) fn format_timestamp(unix_secs: i64) -> String {
    if unix_secs <= 0 {
        return String::new();
    }
    let Some(dt) = DateTime::<Utc>::from_timestamp(unix_secs, 0) else {
        return String::new();
    };
    dt.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_urls_with_flags_and_pagination() {
        assert_eq!(
            reviews_url("123", false, 50, 50),
            "https://manti.vendicated.dev/api/reviewdb/users/123/reviews?flags=2&offset=50&limit=50"
        );
        assert_eq!(
            reviews_url("123", true, 0, 0),
            "https://manti.vendicated.dev/api/reviewdb/users/123/reviews"
        );
    }

    #[test]
    fn parses_reviews_votes_and_permissions() {
        let payload = json!({
            "message": "",
            "reviewCount": 1,
            "hasNextPage": false,
            "hasOptedOut": false,
            "reviews": [{
                "id": 99,
                "comment": "Great person!",
                "timestamp": 1700000000,
                "type": 0,
                "score": 3,
                "sender": {
                    "id": 1,
                    "discordID": "222",
                    "username": "alice",
                    "profilePhoto": "",
                    "badges": []
                }
            }]
        });
        let page = parse_reviews_page(&payload);
        assert_eq!(page.review_count, 1);
        assert_eq!(page.reviews[0].comment, "Great person!");
        assert!(can_delete_review(&page.reviews[0], 111, 222, None));
        assert!(can_delete_review(&page.reviews[0], 111, 111, None));
        assert!(!can_delete_review(&page.reviews[0], 111, 333, None));
        assert!(can_block_author(&page.reviews[0], 111, 111));
        assert!(can_report_review(&page.reviews[0], 333));
        assert!(!can_report_review(&page.reviews[0], 222));
    }
}
