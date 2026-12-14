//! DragFavoriteEmotes (`Equicord/src/equicordplugins/dragFavoriteEmotes/index.tsx`):
//! reorders favorite emojis when dragging one onto another inside the Favorites category.

/// Computes the new favorite emoji list after moving `source_index` to `target_index`
/// following Equicord's index adjustment rule (`targetIndex < sourceIndex ? targetIndex : targetIndex - 1`
/// or swap/insert onto the hovered cell).
pub(crate) fn move_favorite_index(
    list: &[String],
    source_index: usize,
    target_index: usize,
) -> Option<Vec<String>> {
    if source_index >= list.len() || target_index > list.len() || target_index == source_index {
        return None;
    }
    let adjusted = if target_index < source_index {
        target_index
    } else {
        target_index.saturating_sub(1)
    };
    if adjusted >= list.len() || adjusted == source_index {
        return None;
    }
    let mut updated = list.to_vec();
    let item = updated.remove(source_index);
    updated.insert(adjusted, item);
    Some(updated)
}

/// Moves `source_key` to `target_key`'s exact slot inside `list`.
pub(crate) fn reorder_by_keys(
    list: &[String],
    source_key: &str,
    target_key: &str,
) -> Option<Vec<String>> {
    if source_key == target_key {
        return None;
    }
    let from = list.iter().position(|entry| entry == source_key)?;
    let to = list.iter().position(|entry| entry == target_key)?;
    let target_slot = if to > from { to + 1 } else { to };
    move_favorite_index(list, from, target_slot)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_favorite_index_matches_equicord_insertion_adjustment() {
        let base = vec!["a".into(), "b".into(), "c".into(), "d".into()];
        assert_eq!(
            move_favorite_index(&base, 2, 0),
            Some(vec!["c".into(), "a".into(), "b".into(), "d".into()])
        );
        assert_eq!(
            move_favorite_index(&base, 1, 3),
            Some(vec!["a".into(), "c".into(), "b".into(), "d".into()])
        );
        assert_eq!(move_favorite_index(&base, 1, 1), None);
        assert_eq!(move_favorite_index(&base, 1, 2), None);
    }

    #[test]
    fn reorder_by_keys_moves_item_forward_and_backward() {
        let base = vec!["e1".into(), "e2".into(), "e3".into(), "e4".into()];
        assert_eq!(
            reorder_by_keys(&base, "e4", "e2"),
            Some(vec!["e1".into(), "e4".into(), "e2".into(), "e3".into()])
        );
        assert_eq!(
            reorder_by_keys(&base, "e1", "e3"),
            Some(vec!["e2".into(), "e3".into(), "e1".into(), "e4".into()])
        );
        assert_eq!(reorder_by_keys(&base, "e2", "e2"), None);
        assert_eq!(reorder_by_keys(&base, "e1", "missing"), None);
    }
}
