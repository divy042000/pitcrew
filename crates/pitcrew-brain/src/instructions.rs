//! Writing one set of project conventions into every CLI's instruction file.

/// Starts the block pitcrew owns in an instruction file.
pub const START: &str = "<!-- pitcrew:start -->";
/// Ends it.
pub const END: &str = "<!-- pitcrew:end -->";

/// Why a file couldn't be updated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BlockError {
    /// One marker is there without the other, or they are the wrong way round.
    #[error("the pitcrew markers in this file don't pair up; fix them by hand")]
    Unpaired,
}

/// `existing` with the pitcrew block set to `conventions`. Text outside the
/// markers is left exactly as it was. Without markers the block is added at the end.
pub fn replace_block(existing: &str, conventions: &str) -> Result<String, BlockError> {
    let block = format!("{START}\n{}\n{END}", conventions.trim());
    match (existing.find(START), existing.find(END)) {
        (Some(start), Some(end)) if start < end => {
            let after = end + END.len();
            Ok(format!(
                "{}{block}{}",
                existing.get(..start).unwrap_or_default(),
                existing.get(after..).unwrap_or_default()
            ))
        }
        (None, None) => {
            let mut text = existing.to_string();
            if !text.is_empty() {
                if !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push('\n');
            }
            Ok(text + &block + "\n")
        }
        _ => Err(BlockError::Unpaired),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_block_goes_at_the_end() {
        let out = replace_block("# Mine\nkeep me", "Use snake_case.\n").unwrap();
        assert_eq!(
            out,
            format!("# Mine\nkeep me\n\n{START}\nUse snake_case.\n{END}\n")
        );
        assert_eq!(
            replace_block("", "x").unwrap(),
            format!("{START}\nx\n{END}\n")
        );
    }

    #[test]
    fn an_existing_block_is_replaced_and_the_rest_kept_byte_for_byte() {
        let before = format!("top\r\n{START}\nold\n{END}\r\nbottom  \n");
        let out = replace_block(&before, "new").unwrap();
        assert_eq!(out, format!("top\r\n{START}\nnew\n{END}\r\nbottom  \n"));
        // Running it again changes nothing.
        assert_eq!(replace_block(&out, "new").unwrap(), out);
    }

    #[test]
    fn unpaired_markers_are_refused() {
        assert_eq!(
            replace_block(&format!("{START}\nno end"), "x"),
            Err(BlockError::Unpaired)
        );
        assert_eq!(
            replace_block(&format!("{END}\n{START}"), "x"),
            Err(BlockError::Unpaired)
        );
    }
}
