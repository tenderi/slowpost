//! What Amazon SES reports about mail it couldn't deliver, as Amazon SNS
//! posts it: a JSON envelope with the report inside it as a JSON string.

use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// SNS asks whether these reports are wanted: opening the link says yes.
    Confirm { url: String },
    /// Mail to these addresses should stop.
    Stop(Vec<Report>),
    /// Nothing to act on, such as a full mailbox or a delivery.
    Nothing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub email: String,
    /// Marked as spam by its reader, rather than returned by a mail server.
    pub complaint: bool,
    /// What the other mail server said, if anything.
    pub detail: String,
}

/// Only Amazon's own address may be offered to an admin as a link.
fn is_confirm_url(s: &str) -> bool {
    let Ok(u) = url::Url::parse(s) else {
        return false;
    };
    let Some(host) = u.host_str() else {
        return false;
    };
    let region = host.strip_prefix("sns.").and_then(|h| {
        h.strip_suffix(".amazonaws.com")
            .or_else(|| h.strip_suffix(".amazonaws.com.cn"))
    });
    u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && region.is_some_and(|r| {
            !r.is_empty() && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// None if the body isn't something SNS sends.
pub fn parse(body: &str) -> Option<Notice> {
    let envelope: Value = serde_json::from_str(body).ok()?;
    match text(&envelope, "Type") {
        "SubscriptionConfirmation" => {
            let url = text(&envelope, "SubscribeURL");
            is_confirm_url(url).then(|| Notice::Confirm { url: url.into() })
        }
        // SNS also sends a line of plain text when the topic is connected.
        "Notification" => Some(
            serde_json::from_str(text(&envelope, "Message"))
                .map(|m: Value| report(&m))
                .unwrap_or(Notice::Nothing),
        ),
        "UnsubscribeConfirmation" => Some(Notice::Nothing),
        _ => None,
    }
}

fn report(m: &Value) -> Notice {
    // Identity notifications and event publishing name it differently.
    let kind = match text(m, "notificationType") {
        "" => text(m, "eventType"),
        k => k,
    };
    let (list, complaint) = match kind {
        // Transient ones (a full mailbox, a server that's down) pass, and
        // Undetermined ones say nothing about the address.
        "Bounce" if text(&m["bounce"], "bounceType") == "Permanent" => {
            (&m["bounce"]["bouncedRecipients"], false)
        }
        // "not-spam" is a reader taking a complaint back.
        "Complaint" if text(&m["complaint"], "complaintFeedbackType") != "not-spam" => {
            (&m["complaint"]["complainedRecipients"], true)
        }
        _ => return Notice::Nothing,
    };
    let reports = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            // Sometimes with a name: `Anna <anna@example.org>`.
            let email = text(r, "emailAddress");
            let email = email
                .rsplit_once('<')
                .map_or(email, |(_, e)| e.trim_end_matches('>'))
                .trim();
            email.contains('@').then(|| Report {
                email: email.to_string(),
                complaint,
                detail: super::text::one_line(text(r, "diagnosticCode"))
                    .chars()
                    .take(200)
                    .collect(),
            })
        })
        .collect();
    Notice::Stop(reports)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sns(message: Value) -> String {
        json!({"Type": "Notification", "Message": message.to_string()}).to_string()
    }

    fn bounce(kind: &str) -> String {
        sns(json!({"notificationType": "Bounce", "bounce": {
            "bounceType": kind,
            "bouncedRecipients": [{"emailAddress": "Anna <anna@example.org>",
                "diagnosticCode": "smtp; 550 5.1.1\r\n user unknown"}]}}))
    }

    #[test]
    fn reports() {
        assert_eq!(
            parse(&bounce("Permanent")),
            Some(Notice::Stop(vec![Report {
                email: "anna@example.org".into(),
                complaint: false,
                detail: "smtp; 550 5.1.1 user unknown".into(),
            }]))
        );
        for passing in ["Transient", "Undetermined"] {
            assert_eq!(parse(&bounce(passing)), Some(Notice::Nothing));
        }
        let complaint = |feedback: &str| {
            parse(&sns(json!({"eventType": "Complaint", "complaint": {
                "complaintFeedbackType": feedback,
                "complainedRecipients": [{"emailAddress": "anna@example.org"}]}})))
        };
        assert!(matches!(complaint("abuse"), Some(Notice::Stop(r)) if r[0].complaint));
        assert_eq!(complaint("not-spam"), Some(Notice::Nothing));
        let delivery = sns(json!({"notificationType": "Delivery"}));
        assert_eq!(parse(&delivery), Some(Notice::Nothing));
        let hello = json!({"Type": "Notification", "Message": "Successfully validated"});
        assert_eq!(parse(&hello.to_string()), Some(Notice::Nothing));
        for junk in ["", "x", "[]", "{}", "{\"Type\":\"Other\"}"] {
            assert_eq!(parse(junk), None, "{junk}");
        }
    }

    #[test]
    fn only_amazon_can_ask_for_confirmation() {
        let ask = |url: &str| {
            parse(&json!({"Type": "SubscriptionConfirmation", "SubscribeURL": url}).to_string())
        };
        let good = "https://sns.eu-north-1.amazonaws.com/?Action=ConfirmSubscription&Token=x";
        assert_eq!(ask(good), Some(Notice::Confirm { url: good.into() }));
        for bad in [
            "http://sns.eu-north-1.amazonaws.com/",
            "https://sns.eu-north-1.amazonaws.com.example.org/",
            "https://example.org/sns.eu-north-1.amazonaws.com",
            "https://sns.a.b.amazonaws.com/",
            "https://user@sns.eu-north-1.amazonaws.com/",
            "javascript:alert(1)",
            "",
        ] {
            assert_eq!(ask(bad), None, "{bad}");
        }
    }
}
