use crate::consts::UNPACKED_EXTENSION_ID;

/// Origin of an extension id.
pub fn extension_origin(id: &str) -> String {
    format!("chrome-extension://{id}/")
}

/// Whether an origin is the team's unpacked build.
pub fn is_unpacked_origin(origin: &str) -> bool {
    origin == extension_origin(UNPACKED_EXTENSION_ID)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_origin_is_the_scheme_the_id_and_a_slash() {
        assert_eq!(
            extension_origin("idfhaokoogcmdgjaippibfcflfaoafda"),
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/"
        );
    }

    #[test]
    fn only_the_origin_of_the_unpacked_build_counts_as_unpacked() {
        assert!(is_unpacked_origin(
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda/"
        ));
        assert!(!is_unpacked_origin(
            "chrome-extension://idfhaokoogcmdgjaippibfcflfaoafda"
        ));
        assert!(!is_unpacked_origin(
            "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/"
        ));
        assert!(!is_unpacked_origin(""));
    }
}
