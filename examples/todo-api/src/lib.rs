//! A tiny to-do list, used to try pitcrew on a real project.

/// One item on the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Todo {
    /// Its number.
    pub id: u32,
    /// What to do.
    pub title: String,
    /// Whether it is done.
    pub done: bool,
}

/// Adds an item and returns its number.
pub fn add(list: &mut Vec<Todo>, title: &str) -> u32 {
    let id = list.iter().map(|t| t.id).max().map_or(1, |m| m + 1);
    list.push(Todo {
        id,
        title: title.to_string(),
        done: false,
    });
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_start_at_one() {
        let mut list = Vec::new();
        assert_eq!(add(&mut list, "write"), 1);
        assert_eq!(list[0].title, "write");
        assert!(!list[0].done);
    }

    #[test]
    fn numbers_keep_counting() {
        let mut list = Vec::new();
        add(&mut list, "a");
        assert_eq!(add(&mut list, "b"), 2);
    }
}
