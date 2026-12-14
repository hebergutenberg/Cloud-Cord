//! ExportMessages (Equicord `src/equicordplugins/exportMessages`, GPL-3.0-or-later):
//! formats a message or your friends list into exportable text saved to Downloads.

use dc_state::{Id, Message, RELATIONSHIP_FRIEND, Stores};
use std::path::{Path, PathBuf};

/// Formats one `Message` into a plain-text transcript matching Equicord's export layout.
pub(crate) fn format_message_export(message: &Message) -> String {
    let author = message
        .author
        .global_name
        .as_deref()
        .filter(|name| !name.is_empty())
        .unwrap_or(message.author.username.as_str());
    let timestamp = message.timestamp.to_rfc3339();
    let mut lines = vec![
        format!(
            "Author: {author} ({}, ID: {})",
            message.author.username, message.author.id
        ),
        format!("Message ID: {}", message.id),
        format!("Channel ID: {}", message.channel_id),
        format!("Timestamp: {timestamp}"),
    ];
    if let Some(edited) = message.edited_at {
        lines.push(format!("Edited: {}", edited.to_rfc3339()));
    }
    lines.push(String::new());
    lines.push(message.content.clone());

    if !message.attachments.is_empty() {
        lines.push(String::new());
        lines.push("Attachments:".to_owned());
        for attachment in &message.attachments {
            lines.push(format!("- {}: {}", attachment.filename, attachment.url));
        }
    }
    if !message.embeds.is_empty() {
        lines.push(String::new());
        lines.push("Embeds:".to_owned());
        for embed in &message.embeds {
            let title = embed
                .title
                .as_deref()
                .or(embed.url.as_deref())
                .unwrap_or(embed.kind.as_str());
            let suffix = embed
                .url
                .as_deref()
                .map(|url| format!(" ({url})"))
                .unwrap_or_default();
            lines.push(format!("- {title}{suffix}"));
            if let Some(desc) = embed.description.as_deref().filter(|s| !s.is_empty()) {
                lines.push(format!("  {desc}"));
            }
        }
    }
    lines.join("\n")
}

/// Formats all friends (`relationship == 1`) from `stores`, returning `(friend_count, text)`.
pub(crate) fn format_contacts_export(stores: &Stores) -> (usize, String) {
    let mut entries: Vec<(Id, String)> = stores
        .relationships
        .iter()
        .filter(|(_, rel)| **rel == RELATIONSHIP_FRIEND)
        .map(|(user_id, _)| {
            let label = stores.users.get(user_id).map_or_else(
                || format!("Unknown User ({user_id})"),
                |user| match user.global_name.as_deref().filter(|n| !n.is_empty()) {
                    Some(display) if display != user.username => {
                        format!("{display} (@{}, ID: {user_id})", user.username)
                    }
                    _ => format!("@{} (ID: {user_id})", user.username),
                },
            );
            (*user_id, label)
        })
        .collect();
    entries.sort_by_key(|left| left.1.to_lowercase());
    let count = entries.len();
    let body = entries
        .into_iter()
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n");
    (count, body)
}

/// Returns a collision-free path under `folder` for `filename` (`stem (1).ext` etc.).
pub(crate) fn free_path(folder: &Path, filename: &str) -> PathBuf {
    let (stem, extension) = match filename.rsplit_once('.') {
        Some((stem, extension)) => (stem.to_owned(), format!(".{extension}")),
        None => (filename.to_owned(), String::new()),
    };
    let mut candidate = folder.join(filename);
    let mut copy = 1u32;
    while candidate.exists() {
        candidate = folder.join(format!("{stem} ({copy}){extension}"));
        copy += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_state::User;

    #[test]
    fn formats_message_with_author_and_attachments() {
        let message = Message {
            id: 42,
            channel_id: 99,
            author: User {
                id: 7,
                username: "alice".to_owned(),
                global_name: Some("Alice".to_owned()),
                ..User::default()
            },
            content: "Hello export".to_owned(),
            ..serde_default_message()
        };
        let exported = format_message_export(&message);
        assert!(exported.contains("Author: Alice (alice, ID: 7)"));
        assert!(exported.contains("Message ID: 42"));
        assert!(exported.contains("Hello export"));
    }

    fn serde_default_message() -> Message {
        let payload = serde_json::json!({
            "id": "1",
            "channel_id": "2",
            "content": "",
            "timestamp": "2025-01-01T00:00:00Z",
            "author": {"id": "3", "username": "u"},
            "attachments": [],
            "embeds": [],
            "mentions": [],
            "mention_roles": []
        });
        Message::from_value(&payload).expect("message")
    }

    #[test]
    fn formats_only_friends_sorted_by_label() {
        let mut stores = Stores::default();
        stores.relationships.insert(1, RELATIONSHIP_FRIEND);
        stores.relationships.insert(2, 2); // blocked
        stores.relationships.insert(3, RELATIONSHIP_FRIEND);
        stores.users.insert(
            1,
            User {
                id: 1,
                username: "zoe".to_owned(),
                ..User::default()
            },
        );
        stores.users.insert(
            3,
            User {
                id: 3,
                username: "amy".to_owned(),
                global_name: Some("Amy".to_owned()),
                ..User::default()
            },
        );
        let (count, text) = format_contacts_export(&stores);
        assert_eq!(count, 2);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "@zoe (ID: 1)");
        assert_eq!(lines[1], "Amy (@amy, ID: 3)");
    }
}
