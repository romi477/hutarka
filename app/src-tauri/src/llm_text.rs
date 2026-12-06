//! What the user reads when a request to the model cannot be made or fails:
//! a plain sentence that says what happened and what to do, never the raw
//! error of the HTTP client. The raw error still goes to the log.

use hutarka_llm::Error;

/// No key saved yet.
pub const NO_KEY: &str = "No Anthropic API key. Add it in Settings › General.";

/// The key is saved, but Anthropic refused it.
pub const KEY_REFUSED: &str = "Anthropic refused the API key. Check it in Settings › General.";

/// The text for `error`.
pub fn describe(error: &Error) -> String {
    match error {
        Error::MissingKey => NO_KEY.to_string(),
        Error::Api {
            status: 401 | 403, ..
        } => KEY_REFUSED.to_string(),
        Error::Api { status: 429, .. } => {
            "Anthropic's rate limit is reached. Wait a moment and try again.".to_string()
        }
        Error::Api { status, .. } if *status >= 500 => {
            format!("Anthropic is not available right now (HTTP {status}). Try again in a moment.")
        }
        Error::Network(_) => {
            "Cannot reach Anthropic. Check the internet connection and try again.".to_string()
        }
        other => other.to_string(),
    }
}

/// A message no other request would get past: a missing or refused key.
pub fn is_key_problem(message: &str) -> bool {
    message == NO_KEY || message == KEY_REFUSED
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(status: u16) -> Error {
        Error::Api {
            status,
            message: "raw".into(),
        }
    }

    #[test]
    fn a_missing_or_refused_key_says_where_to_fix_it() {
        assert_eq!(describe(&Error::MissingKey), NO_KEY);
        assert_eq!(describe(&api(401)), KEY_REFUSED);
        assert_eq!(describe(&api(403)), KEY_REFUSED);
        assert!(is_key_problem(NO_KEY) && is_key_problem(KEY_REFUSED));
        assert!(!is_key_problem("Anthropic is not available"));
    }

    #[test]
    fn other_failures_are_plain_sentences() {
        assert!(describe(&api(429)).contains("rate limit"));
        assert!(describe(&api(529)).contains("HTTP 529"));
        assert!(describe(&Error::Network("tcp connect error".into())).contains("Cannot reach"));
        assert!(!describe(&Error::Network("tcp connect error".into())).contains("tcp"));
        // Anything else keeps the client's own words.
        assert_eq!(describe(&api(400)), "API error 400: raw");
        assert_eq!(describe(&Error::Empty), "the model returned no text");
    }
}
