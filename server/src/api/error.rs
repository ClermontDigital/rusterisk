//! Errors as callers see them. What went wrong inside goes to the log and not into the answer.

use std::{
    fmt::Display,
    sync::LazyLock,
    time::{Duration, Instant},
};

use ::types::OfficeId;
use axum::{
    Json,
    http::{
        HeaderName, HeaderValue, StatusCode,
        header::{
            CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, REFERRER_POLICY, RETRY_AFTER,
            STRICT_TRANSPORT_SECURITY, WWW_AUTHENTICATE, X_CONTENT_TYPE_OPTIONS,
        },
    },
    response::{IntoResponse, Response},
};
use link::Broken;
use serde::Serialize;
use serde_json::{Map, Value, json};
use tracing::{error, warn};

use super::{LINES_FOR_STRANGERS, limit::LogLimit};
use crate::{
    db::{
        Action, Changed, DbError, Emergency, EndsCalls, HoursError, LineError, NoRoute,
        OfficeError, Place, Taken, Use, User, Why, WhyNoRoute,
    },
    mail::MailTrouble,
    signin::passwords::HashError,
    types::Invalid,
};

/// Every page says this first, also one that is not from `web/`, where `index.html` has it.
pub const FIRST_WORDS: &str = "Do not count on the office's desk phones in an emergency. Call \
                               from a mobile phone.";

/// Before a client asks again whether the pages are open.
const SHUT_FOR: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: &'static str,
    retry_after: Option<Duration>,
}

impl ApiError {
    pub const NOT_FOUND: Self = Self::new(
        StatusCode::NOT_FOUND,
        "not_found",
        "There is no such thing here.",
    );
    /// Nobody who opens the pages in a browser can cause this.
    pub const OTHER_HOST: Self = Self::new(
        StatusCode::MISDIRECTED_REQUEST,
        "bad_request",
        "This server only answers to the name in RUSTERISK_NAME.",
    );
    pub const CALL_NOT_FOUND: Self = Self::new(
        StatusCode::NOT_FOUND,
        "call_not_found",
        "There is no such call for this phone.",
    );
    pub const NUMBER_NOT_FOUND: Self = Self::new(
        StatusCode::NOT_FOUND,
        "number_not_found",
        "This number is on none of the lines.",
    );
    pub const METHOD_NOT_ALLOWED: Self = Self::new(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "This address does not support that method.",
    );
    pub const UNAUTHORIZED: Self = Self::new(
        StatusCode::UNAUTHORIZED,
        "unauthorized",
        "Sign in first. Until there is an account, scripts can use the token in /data/admin-token.",
    );
    /// Said whatever the token was. Scripts that used the right one have to learn why it stopped.
    pub const ADMIN_TOKEN_ENDED: Self = Self::new(
        StatusCode::UNAUTHORIZED,
        "admin_token_ended",
        "The admin token stopped working when the first account was made, and scripts cannot use \
         this service for now. Sign in on the web pages.",
    );
    pub const NO_RULE: Self =
        Self::new(StatusCode::FORBIDDEN, "forbidden", "Nobody may call this.");
    pub const INTERNAL: Self = Self::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Something went wrong. The server's log has the details.",
    );
    pub const DATABASE_HELD: Self = Self {
        retry_after: Some(Duration::from_secs(60)),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "database_held",
            "Nothing was changed, because another program holds the server's database, for example \
             to copy it. Try again in a minute. This does not stop phones or calls.",
        )
    };
    pub const EXTENSION_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "extension_exists",
        "There already is an extension with this number.",
    );
    /// Colleagues dial groups and extensions in the same way.
    pub const NUMBER_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "number_exists",
        "There already is a group with this number.",
    );
    pub const NAME_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "name_exists",
        "There already is a group with this name.",
    );
    pub const INVALID_MEMBER: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_member",
        "Each member of a group is the number of an extension.",
    );
    pub const INVALID_TARGET: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_target",
        "A call that nobody takes can go to an extension or to a group that exists, or it ends.",
    );
    /// The same for a number of the public network, which can also lead to a sentence.
    pub const INVALID_NUMBER_TARGET: Self = Self {
        message: "A call to a number can go to an extension, to its messages or to a group, if that \
                  exists, or the number is closed or not in use.",
        ..Self::INVALID_TARGET
    };
    pub const SETTING_MISSING: Self = Self::new(
        StatusCode::CONFLICT,
        "setting_missing",
        "A setting on the machine is missing, and without it nothing can be added or raised that \
         can cost money. Whoever runs the server has to set it.",
    );
    pub const TOO_MANY_MINUTES: Self = Self::new(
        StatusCode::CONFLICT,
        "too_many_minutes",
        "This is more than RUSTERISK_MOST_MINUTES_A_DAY allows on this machine.",
    );
    pub const LINES_FULL: Self = Self::new(
        StatusCode::CONFLICT,
        "lines_full",
        "This site has as many lines as it can have. Remove one first.",
    );
    pub const NUMBERS_FULL: Self = Self::new(
        StatusCode::CONFLICT,
        "numbers_full",
        "This site has as many numbers as it can have. Remove one first.",
    );
    pub const LINE_NAME_EXISTS: Self = Self {
        message: "There already is a line with this name.",
        ..Self::NAME_EXISTS
    };
    pub const OFFICE_NAME_EXISTS: Self = Self {
        message: "There already is an office with this name.",
        ..Self::NAME_EXISTS
    };
    pub const HOURS_NAME_EXISTS: Self = Self {
        message: "There already are hours with this name.",
        ..Self::NAME_EXISTS
    };
    pub const LINE_NUMBER_EXISTS: Self = Self {
        message: "This number is on a line already.",
        ..Self::NUMBER_EXISTS
    };
    pub const NUMBER_TWICE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_numbers",
        "The request has this number more than once.",
    );
    pub const INVALID_LINE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_line",
        "There is no such line.",
    );
    pub const INVALID_OFFICE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_office",
        "There is no such office.",
    );
    pub const OFFICES_FULL: Self = Self::new(
        StatusCode::CONFLICT,
        "offices_full",
        "This site has as many offices as it can have. Remove one first.",
    );
    pub const LAST_OFFICE: Self = Self::new(
        StatusCode::CONFLICT,
        "last_office",
        "This is the only office, and a site has to have one.",
    );
    pub const OFFICE_WITHOUT_AREA_CODE: Self = Self::new(
        StatusCode::CONFLICT,
        "office_without_area_code",
        "With several offices, each needs an area code. Without one, nobody knows where a number \
         with eight digits is that somebody dials there.",
    );
    pub const PUBLIC_NETWORK: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "public_network",
        "This is on the internet and not in an office. Phones are known by the address that they \
         have in their own network, such as 192.168.1.0/24.",
    );
    pub const NETWORK_TAKEN: Self = Self::new(
        StatusCode::CONFLICT,
        "network_taken",
        "Some of this network belongs to another office already.",
    );
    pub const INVALID_DESK_PHONE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_phone",
        "There is no such desk phone.",
    );
    pub const DESK_PHONE_TWICE: Self = Self {
        message: "The request has this phone more than once.",
        ..Self::INVALID_DESK_PHONE
    };
    pub const INVALID_ZONE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_zone",
        "This is not the name of a time zone, such as Australia/Melbourne.",
    );
    pub const INVALID_OPENING: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_opening",
        "An opening ends after it has begun, on the same day, and no two of a day overlap. Past \
         midnight it needs two: until 24:00, and from 00:00 on the next day.",
    );
    pub const TOO_MANY_OPENINGS: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "too_many_openings",
        "A day has 3 openings at most.",
    );
    pub const TOO_MANY_DAYS: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "too_many_days",
        "Hours can have 50 days at most that differ. Remove some that are over.",
    );
    pub const DAY_TWICE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "day_twice",
        "The request has this day more than once.",
    );
    pub const HOURS_CHANGED: Self = Self::new(
        StatusCode::CONFLICT,
        "changed_elsewhere",
        "These hours were changed somewhere else since they were read. Nothing was changed. \
         Read them again first.",
    );
    pub const INVALID_HOURS: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_hours",
        "There are no such hours.",
    );
    pub const INVALID_CALLBACK: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_callback",
        "Emergency services can only call back to an extension that exists.",
    );
    pub const NO_AREA_CODE: Self = Self::new(
        StatusCode::CONFLICT,
        "no_area_code",
        "An office with a line needs an area code. Without one, nobody knows where a number with \
         eight digits is.",
    );
    pub const OTHER_AREA_CODE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_area_code",
        "The office has another area code already.",
    );
    pub const INVALID_OUTSIDE_NUMBER: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_number",
        "This is not a number that a line can have.",
    );
    pub const NOT_SHOWABLE: Self = Self {
        message: "People who are called see this number, so it cannot begin with 13, 1300, 1800 or \
                  190.",
        ..Self::INVALID_OUTSIDE_NUMBER
    };
    pub const NO_TEST_CALL: Self = Self::new(
        StatusCode::CONFLICT,
        "no_test_call",
        "Since this line was changed last, and within 24 hours, nobody has called over it so that \
         its main number was shown, somebody answered and was heard. Hang up first.",
    );
    pub const NOT_PROVEN: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "not_proven",
        "A line is only proven if all three are so.",
    );
    pub const NOT_ON_THIS_LINE: Self = Self {
        message: "The main number has to be one of the numbers on this line.",
        ..Self::INVALID_OUTSIDE_NUMBER
    };
    pub const NEVER_SHOWN: Self = Self {
        message: "The provider of this line always shows the main number of the line, so nobody would \
                  see this one.",
        ..Self::INVALID_OUTSIDE_NUMBER
    };
    pub const INVALID_NETWORK: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_network",
        "No provider can be there.",
    );
    pub const INVALID_HOST: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_host",
        "No provider can be there.",
    );
    pub const NEEDS_ADDRESS: Self = Self {
        message: "A box of the provider in the office needs its address here, and not a name.",
        ..Self::INVALID_HOST
    };
    pub const PRIVATE_NETWORK: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "private_network",
        "This is in a private network, such as that of an office. Only a provider whose box stands \
         in the office can be there, and then \"inside\" has to say so.",
    );
    pub const TOO_MANY_PRIVATE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "too_many_private",
        "A box of the provider in the office has 4 addresses at most. Enter those, and not the \
         whole network.",
    );
    pub const PASSWORD_NEEDED: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "password_needed",
        "Enter the password that the provider has given you for this line. The one that is stored \
         goes only to the server that it was entered for, or it cannot be read any more.",
    );
    pub const INVALID_LIMIT: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_limit",
        "The first line brings the limits for calls to the outside. Without a line there are none, \
         and later lines have to leave them out.",
    );
    pub const INVALID_ORDER: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_order",
        "The order has to name each line once.",
    );
    pub const IN_USE: Self = Self::new(
        StatusCode::CONFLICT,
        "in_use",
        "Something else still needs this. Change that first.",
    );
    /// Whoever means it says so with `without_emergency`.
    pub const LAST_ROUTE: Self = Self::new(
        StatusCode::CONFLICT,
        "last_route",
        "This takes away the last route for calls to emergency services of an office. Nothing was \
         changed.",
    );
    pub const TOO_MANY_DEVICES: Self = Self::new(
        StatusCode::CONFLICT,
        "too_many_devices",
        "This extension has as many devices as it can have. Remove one first.",
    );
    pub const TOO_MANY_ORIGINS: Self = Self::new(
        StatusCode::CONFLICT,
        "too_many_origins",
        "There are as many addresses of pages as there can be. Remove one first.",
    );
    pub const ORIGIN_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "origin_exists",
        "Pages from this address can be phones already.",
    );
    pub const TOO_MANY_CONNECTIONS: Self = Self::new(
        StatusCode::CONFLICT,
        "too_many_connections",
        "There are as many connections of other systems as there can be. Remove one first.",
    );
    pub const CONNECTION_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "connection_exists",
        "A connection of another system has this name already.",
    );
    pub const NO_BROWSER: Self = Self::new(
        StatusCode::CONFLICT,
        "no_browser",
        "Nobody has said that the person of this extension calls with a page in a browser.",
    );
    pub const NOT_IN_RANGE: Self = Self::new(
        StatusCode::CONFLICT,
        "not_in_range",
        "This connection cannot give out this number. An administrator says which ones it can.",
    );
    pub const SECRET_AND_COOKIE: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "secret_and_cookie",
        "A request with the secret of a connection must not have a session cookie as well.",
    );
    /// For the connection of another system.
    pub const NO_RIGHT: Self = Self::new(
        StatusCode::FORBIDDEN,
        "no_right",
        "This connection may not do that. An administrator says what it may do.",
    );
    pub const ENGINE_UNREACHABLE: Self = Self {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "engine_unreachable",
        message: "The call engine cannot be reached right now. Try again in a moment.",
        retry_after: Some(Duration::from_secs(5)),
    };
    pub const TICKET_REFUSED: Self = Self {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "ticket_refused",
        message: "The call engine did not take the ticket. Try again in a moment.",
        retry_after: Some(Duration::from_secs(5)),
    };
    pub const SITE_FULL: Self = Self::new(
        StatusCode::CONFLICT,
        "site_full",
        "This site has as many extensions, phones, groups or hours as it can have. Remove one \
         first.",
    );
    pub const BREAKS_RULE: Self = Self::new(
        StatusCode::CONFLICT,
        "breaks_rule",
        "The call engine would refuse this, so nothing was changed. The server's log says why.",
    );
    pub const NO_APP_ADDRESS: Self = Self::new(
        StatusCode::CONFLICT,
        "no_app_address",
        "The server does not know which address the app should use. Set RUSTERISK_WS_URL.",
    );
    /// The same for a code that never existed, was used, or expired.
    pub const INVALID_CODE: Self = Self::new(
        StatusCode::FORBIDDEN,
        "invalid_code",
        "This pairing code is not valid. It works once, for a short time.",
    );

    pub const SIGN_IN_OFF: Self = Self::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "sign_in_off",
        "The server cannot check who you are, because something is wrong with its files or \
         settings. Its log says what. This does not stop phones or calls.",
    );
    /// The same whichever part was wrong, and whether or not there is such an account.
    pub const SIGN_IN_FAILED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "sign_in_failed",
        "The name, the password or the code is wrong. Each code works once, so wait for the next \
         one before you try again.",
    );
    pub const CONFIRM_FAILED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "confirm_failed",
        "The password or the code is wrong. Each code works once, so wait for the next one before \
         you try again.",
    );
    pub const INVALID_FIELDS: Self = Self::new(
        StatusCode::BAD_REQUEST,
        "invalid_body",
        "The body is missing a field, has one that is not known here, or one of the wrong type.",
    );
    /// Nothing else is wrong with it.
    pub const CONFIRM_NEEDED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "confirm_needed",
        "This needs your password and a code. Nothing was changed yet.",
    );
    pub const NEEDS_ACCOUNT: Self = Self::new(
        StatusCode::FORBIDDEN,
        "needs_account",
        "Only someone who is signed in with an account can do this.",
    );
    pub const WRONG_ORIGIN: Self = Self::new(
        StatusCode::FORBIDDEN,
        "wrong_origin",
        "This request does not come from the address of this site. Open Rusterisk at the address in \
         RUSTERISK_URL.",
    );
    /// The same for a code that never existed, was used, or expired.
    pub const INVALID_SETUP_CODE: Self = Self::new(
        StatusCode::FORBIDDEN,
        "invalid_setup_code",
        "This setup code is not valid. It works once.",
    );
    pub const OTHER_ACCOUNT: Self = Self::new(
        StatusCode::FORBIDDEN,
        "other_account",
        "This setup code only sets up the account it was made for. Enter the name of that account.",
    );
    pub const ACCOUNT_EXISTS: Self = Self::new(
        StatusCode::CONFLICT,
        "account_exists",
        "There already is an account with this name.",
    );
    pub const LAST_ACCOUNT: Self = Self::new(
        StatusCode::CONFLICT,
        "last_account",
        "This is the last account that can sign in, so it has to stay.",
    );
    pub const WRONG_CODE: Self = Self::new(
        StatusCode::FORBIDDEN,
        "wrong_code",
        "This is not the code that the authenticator shows now. If it is, check that the clocks of \
         the phone and of the server are right.",
    );
    pub const ENROLMENT_ENDED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "enrolment_ended",
        "This took too long, or too many codes were wrong. Start again.",
    );
    pub const NOT_ALLOWED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "not_allowed",
        "Administrators cannot play the messages of others here. Whoever runs the server decides \
         that, with RUSTERISK_ADMINS_PLAY_VOICEMAIL.",
    );
    /// The same for a message of someone else.
    pub const MESSAGE_NOT_FOUND: Self = Self::new(
        StatusCode::NOT_FOUND,
        "message_not_found",
        "This message is not there any more.",
    );
    pub const RECORDING_UNAVAILABLE: Self = Self {
        retry_after: Some(Duration::from_secs(60)),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "recording_unavailable",
            "The recording cannot be read right now. Try again in a minute.",
        )
    };
    pub const NO_SUCH_PART: Self = Self::new(
        StatusCode::RANGE_NOT_SATISFIABLE,
        "no_such_part",
        "The recording is shorter than that.",
    );
    pub const INVALID_LINK: Self = Self::new(
        StatusCode::FORBIDDEN,
        "invalid_link",
        "This link does not work, or no longer does.",
    );
    pub const LINK_EXPIRED: Self = Self::new(
        StatusCode::FORBIDDEN,
        "link_expired",
        "This link has expired.",
    );
    pub const NO_MAIL_ADDRESS: Self = Self::new(
        StatusCode::CONFLICT,
        "no_mail_address",
        "There is no address to send this to.",
    );
    pub const MAIL_NOT_CONFIGURED: Self = Self::new(
        StatusCode::CONFLICT,
        "mail_not_configured",
        "This server cannot send mail. Its settings for that are missing or wrong.",
    );
    pub const MAIL_FAILED: Self = Self::new(
        StatusCode::BAD_GATEWAY,
        "mail_failed",
        "The mail server did not take the mail. The server's log says more.",
    );
    pub const UPDATE_ON_TRIAL: Self = Self {
        retry_after: Some(SHUT_FOR),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "update_on_trial",
            "An update is being tried.",
        )
    };
    pub const DATA_WAITS: Self = Self {
        retry_after: Some(SHUT_FOR),
        ..Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "data_waits",
            "These pages are shut.",
        )
    };
    /// Whoever is told this has not used up a try.
    pub const TOO_MANY_SIGN_INS: Self = Self {
        retry_after: Some(Duration::from_secs(5)),
        ..Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_sign_ins",
            "Too many people are signing in at the same time. Try again in a few seconds.",
        )
    };
    pub const TOO_MANY_AT_ONCE: Self = Self {
        retry_after: Some(Duration::from_secs(1)),
        ..Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_requests",
            "There are too many requests from this address at the same time. Try again in a moment.",
        )
    };

    pub const fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
            retry_after: None,
        }
    }

    pub fn too_many_attempts(wait: Duration) -> Self {
        Self {
            retry_after: Some(wait),
            ..Self::from_status(StatusCode::TOO_MANY_REQUESTS)
        }
    }

    /// For the connection of another system that asks too often.
    pub fn too_many_requests(wait: Duration) -> Self {
        Self {
            retry_after: Some(wait),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_requests",
                "This connection asks too often. Wait before you try again.",
            )
        }
    }

    /// The same for tickets.
    pub fn too_many_tickets(wait: Duration) -> Self {
        Self {
            retry_after: Some(wait),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "too_many_tickets",
                "This connection asks for too many tickets. Wait before you try again.",
            )
        }
    }

    /// The same with these words.
    pub fn saying(self, message: &str) -> Response {
        self.answer(message, &Map::new())
    }

    fn answer(self, message: &str, details: &Map<String, Value>) -> Response {
        let body = Body {
            error: Detail {
                code: self.code,
                message,
                details,
            },
        };
        let mut response = (self.status, Json(body)).into_response();
        response.extensions_mut().insert(Code(self.code));
        let headers = response.headers_mut();
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        if let Some(wait) = self.retry_after {
            headers.insert(RETRY_AFTER, HeaderValue::from(wait.as_secs().max(1)));
        }
        response
    }

    /// Only words, for a person who has opened a page.
    pub fn as_page(self, message: &str) -> Response {
        let mut response = self.saying(message);
        let plain = HeaderValue::from_static("text/plain; charset=utf-8");
        response.headers_mut().insert(CONTENT_TYPE, plain);
        *response.body_mut() = format!("{FIRST_WORDS}\n\n{message}\n").into();
        response
    }

    /// For refusals that come from the HTTP library and have no text we would want to show.
    pub fn from_status(status: StatusCode) -> Self {
        let (code, message) = match status {
            StatusCode::PAYLOAD_TOO_LARGE => ("too_large", "The request is too large."),
            StatusCode::UNSUPPORTED_MEDIA_TYPE => (
                "not_json",
                "The body must be JSON, with the content type application/json.",
            ),
            StatusCode::TOO_MANY_REQUESTS => (
                "too_many_attempts",
                "Too many attempts. Wait a minute and try again.",
            ),
            StatusCode::SERVICE_UNAVAILABLE => ("too_slow", "The request took too long."),
            status if status.is_client_error() => ("bad_request", "The request is not valid."),
            _ => return Self::INTERNAL,
        };
        Self::new(status, code, message)
    }
}

impl From<Invalid> for ApiError {
    fn from(invalid: Invalid) -> Self {
        Self::new(StatusCode::BAD_REQUEST, invalid.code, invalid.message)
    }
}

impl From<HashError> for ApiError {
    fn from(error: HashError) -> Self {
        failed(&error)
    }
}

/// Anyone can cause this while something is wrong with the database.
fn failed(error: &dyn Display) -> ApiError {
    static LOGGED: LazyLock<LogLimit> = LazyLock::new(|| LogLimit::new(LINES_FOR_STRANGERS));
    if let Some(left_out) = LOGGED.line(Instant::now()) {
        error!(%error, left_out, "a request failed");
    }
    ApiError::INTERNAL
}

impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        match error {
            DbError::NotFound => Self::NOT_FOUND,
            DbError::TooManyDevices => Self::TOO_MANY_DEVICES,
            DbError::TooManyOrigins => Self::TOO_MANY_ORIGINS,
            DbError::Taken(Taken::Origin) => Self::ORIGIN_EXISTS,
            DbError::TooManyConnections => Self::TOO_MANY_CONNECTIONS,
            DbError::Taken(Taken::ConnectionName) => Self::CONNECTION_EXISTS,
            DbError::NoBrowser => Self::NO_BROWSER,
            DbError::NotInRange => Self::NOT_IN_RANGE,
            DbError::Taken(Taken::Name) => Self::NAME_EXISTS,
            DbError::Taken(Taken::OfficeName) => Self::OFFICE_NAME_EXISTS,
            DbError::Taken(Taken::HoursName) => Self::HOURS_NAME_EXISTS,
            DbError::Taken(Taken::ByGroup) => Self::NUMBER_EXISTS,
            DbError::Taken(Taken::ByExtension) => Self::EXTENSION_EXISTS,
            DbError::NoSuchMember(_) => Self::INVALID_MEMBER,
            DbError::NoSuchTarget => Self::INVALID_TARGET,
            DbError::InUse(_) => Self::IN_USE,
            DbError::LastRoute { .. } => Self::LAST_ROUTE,
            DbError::Line(error) => refused_line(error).error,
            DbError::Office(error) => refused_office(error).error,
            DbError::Hours(error) => refused_hours(error).error,
            DbError::LastAccount => Self::LAST_ACCOUNT,
            DbError::NotLetIn => Self::UNAUTHORIZED,
            DbError::InvalidLink => Self::INVALID_LINK,
            DbError::LinkExpired => Self::LINK_EXPIRED,
            // The limits are the only rules for the site as a whole that a change can break.
            DbError::BreaksRule(broken) if &*broken.row == "site" => Self::SITE_FULL,
            DbError::BreaksRule(Broken { row, rule }) => {
                warn!(%row, %rule, "a change was refused, because it would break a rule");
                Self::BREAKS_RULE
            }
            DbError::Held => {
                failed(&error);
                Self::DATABASE_HELD
            }
            error => failed(&error),
        }
    }
}

impl From<MailTrouble> for ApiError {
    fn from(trouble: MailTrouble) -> Self {
        match trouble {
            MailTrouble::Db(error) => error.into(),
            MailTrouble::NoAddress => Self::NO_MAIL_ADDRESS,
            MailTrouble::NotConfigured => Self::MAIL_NOT_CONFIGURED,
            MailTrouble::Failed => Self::MAIL_FAILED,
            MailTrouble::TooMany(wait) => Self {
                message: "Too many mails were asked for. Wait before you try again.",
                ..Self::too_many_attempts(wait)
            },
        }
    }
}

/// Goes with the answer, so that the log can name the limit or the rule.
#[derive(Clone, Copy)]
pub struct Code(pub &'static str);

#[derive(Serialize)]
struct Body<'a> {
    error: Detail<'a>,
}

#[derive(Serialize)]
struct Detail<'a> {
    code: &'static str,
    message: &'a str,
    #[serde(flatten)]
    details: &'a Map<String, Value>,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        self.saying(self.message)
    }
}

/// An error that says what it is about. Nothing in it comes from the request.
#[derive(Debug)]
pub struct Detailed {
    error: ApiError,
    details: Map<String, Value>,
}

impl Detailed {
    /// What is wrong with this field, as the body calls it.
    pub fn field(field: &'static str, invalid: Invalid) -> Self {
        Self::from(ApiError::from(invalid)).with("field", field)
    }

    /// There is no extension with the number at this place, counted from 0.
    pub fn no_such_member(at: u32) -> Self {
        let error = Self::from(ApiError::INVALID_MEMBER);
        error.with("field", "members").with("at", at)
    }

    pub fn no_such_target() -> Self {
        Self::from(ApiError::INVALID_TARGET).with("field", "next")
    }

    /// The same for where calls to a number of the public network go.
    pub fn no_such_number_target(place: Place) -> Self {
        Self::from(ApiError::INVALID_NUMBER_TARGET).at(place)
    }

    /// Everything is right, and this is what would happen.
    pub fn confirm_needed(changed: &Changed) -> Self {
        let mut error = Self::from(ApiError::CONFIRM_NEEDED);
        if let Some((extensions, phones)) = changed.can_call_outside {
            let who = json!({ "extensions": extensions, "phones": phones });
            error = error.with("can_call_outside", who);
        }
        if let Some(Emergency {
            lines,
            offices,
            phones,
            proofs,
        }) = &changed.emergency
        {
            let offices: Vec<_> = offices.iter().map(without_route).collect();
            let phones = phones.iter().map(|(id, name, many)| {
                let mut office = named(id.0, name);
                office["phones"] = json!(many);
                office
            });
            let phones: Vec<_> = phones.collect();
            error = error.with(
                "emergency",
                json!({
                    "lines": lines,
                    "offices": offices,
                    "phones": phones,
                    "proofs": proofs,
                }),
            );
        }
        if let Some(ends) = changed.ends_calls {
            let calls = match ends {
                EndsCalls::Now(calls) => Some(calls),
                EndsCalls::NotKnown => None,
            };
            error = error.with("ends_calls", calls);
        }
        // New numbers are written as people dial them. What is confirmed is what they were read as.
        if changed.action == Action::AddNumbers {
            error = error.with("numbers", changed.numbers.clone());
        }
        error
    }

    /// Where in the body it is, as that calls it. A place in a list is counted from 0.
    pub fn at(self, Place { field, at }: Place) -> Self {
        let error = self.with("field", field);
        match at {
            Some(at) => error.with("at", at),
            None => error,
        }
    }

    fn with(mut self, name: &'static str, value: impl Into<Value>) -> Self {
        self.details.insert(name.into(), value.into());
        self
    }
}

impl From<ApiError> for Detailed {
    fn from(error: ApiError) -> Self {
        Self {
            error,
            details: Map::new(),
        }
    }
}

impl From<DbError> for Detailed {
    fn from(error: DbError) -> Self {
        match error {
            DbError::BreaksRule(Broken { row, rule }) => Self::from(ApiError {
                message: "The call engine would refuse this, so nothing was changed.",
                ..ApiError::BREAKS_RULE
            })
            .with("row", &*row)
            .with("rule", &*rule),
            DbError::Taken(taken) => {
                let field = match taken {
                    Taken::Name | Taken::OfficeName | Taken::HoursName | Taken::ConnectionName => {
                        "name"
                    }
                    Taken::ByGroup | Taken::ByExtension => "number",
                    Taken::Origin => "origin",
                };
                Self::from(ApiError::from(DbError::Taken(taken))).with("field", field)
            }
            DbError::NoSuchMember(at) => Self::no_such_member(at),
            DbError::NoSuchTarget => Self::no_such_target(),
            DbError::InUse(uses) => {
                let by: Vec<_> = uses.by.iter().map(in_use_by).collect();
                Self::from(ApiError::IN_USE)
                    .with("used_by", by)
                    .with("more", uses.more)
            }
            DbError::LastRoute { why, offices } => {
                let why = match why {
                    WhyNoRoute::RouteRemoved => "route_removed",
                    WhyNoRoute::LineRemoved => "line_removed",
                    WhyNoRoute::LineMoved => "line_moved",
                };
                let offices = offices.iter().map(|office| {
                    let mut office = without_route(office);
                    office["kind"] = json!("office");
                    office["why"] = json!(why);
                    office
                });
                Self::from(ApiError::LAST_ROUTE).with("offices", offices.collect::<Vec<_>>())
            }
            DbError::Line(error) => refused_line(error),
            DbError::Office(error) => refused_office(error),
            DbError::Hours(error) => refused_hours(error),
            error => ApiError::from(error).into(),
        }
    }
}

/// Why a line, or what it needs, cannot be like this.
fn refused_line(error: LineError) -> Detailed {
    let field = |error: ApiError, field| Detailed::from(error).at(Place::field(field));
    match error {
        LineError::SettingMissing(settings) => {
            Detailed::from(ApiError::SETTING_MISSING).with("settings", settings)
        }
        LineError::TooManyMinutes { field, most } => Detailed::from(ApiError::TOO_MANY_MINUTES)
            .with("field", field)
            .with("most", most),
        LineError::LinesFull => ApiError::LINES_FULL.into(),
        LineError::NumbersFull => ApiError::NUMBERS_FULL.into(),
        LineError::NameExists => field(ApiError::LINE_NAME_EXISTS, "name"),
        LineError::NumberExists(place) => Detailed::from(ApiError::LINE_NUMBER_EXISTS).at(place),
        LineError::NoSuchNumber(place) => Detailed::from(ApiError::NUMBER_NOT_FOUND).at(place),
        LineError::NumberTwice(place) => Detailed::from(ApiError::NUMBER_TWICE).at(place),
        LineError::NoSuchLine => field(ApiError::INVALID_LINE, "line"),
        LineError::NoSuchOffice => field(ApiError::INVALID_OFFICE, "office"),
        LineError::NoSuchTarget(place) => Detailed::no_such_number_target(place),
        LineError::NoSuchCallback => field(ApiError::INVALID_CALLBACK, "callback"),
        LineError::NoAreaCode => field(ApiError::NO_AREA_CODE, "area_code"),
        LineError::OtherAreaCode => field(ApiError::OTHER_AREA_CODE, "area_code"),
        LineError::NotANumber(place) => Detailed::from(ApiError::INVALID_OUTSIDE_NUMBER).at(place),
        LineError::NotShowable(place) => Detailed::from(ApiError::NOT_SHOWABLE).at(place),
        LineError::NeverShown(place) => Detailed::from(ApiError::NEVER_SHOWN).at(place),
        LineError::NotOnThisLine => field(ApiError::NOT_ON_THIS_LINE, "main_number"),
        LineError::Nobody(place) => {
            let error = match place.at {
                Some(_) => ApiError::INVALID_NETWORK,
                None => ApiError::INVALID_HOST,
            };
            Detailed::from(error).at(place)
        }
        LineError::Private(place) => Detailed::from(ApiError::PRIVATE_NETWORK).at(place),
        LineError::NeedsAddress => field(ApiError::NEEDS_ADDRESS, "server"),
        LineError::TooManyPrivate => field(ApiError::TOO_MANY_PRIVATE, "networks"),
        LineError::PasswordNeeded => field(ApiError::PASSWORD_NEEDED, "sign_in.password"),
        LineError::NoKey => ApiError::SIGN_IN_OFF.into(),
        LineError::Limits => field(ApiError::INVALID_LIMIT, "limits"),
        LineError::Order => field(ApiError::INVALID_ORDER, "lines"),
        LineError::NoTestCall => ApiError::NO_TEST_CALL.into(),
    }
}

/// The same for an office.
fn refused_office(error: OfficeError) -> Detailed {
    let of = |error: ApiError, id: OfficeId, name: &str| {
        Detailed::from(error).with("office", named(id.0, name))
    };
    match error {
        OfficeError::Full => ApiError::OFFICES_FULL.into(),
        OfficeError::Last => ApiError::LAST_OFFICE.into(),
        OfficeError::NoAreaCodeIn(id, name) => of(ApiError::OFFICE_WITHOUT_AREA_CODE, id, &name),
        OfficeError::Nobody(place) => Detailed::from(ApiError::INVALID_NETWORK).at(place),
        OfficeError::OnTheInternet(place) => Detailed::from(ApiError::PUBLIC_NETWORK).at(place),
        OfficeError::NetworkTaken(place, id, name) => {
            of(ApiError::NETWORK_TAKEN, id, &name).at(place)
        }
        OfficeError::NoSuchDeskPhone(place) => {
            Detailed::from(ApiError::INVALID_DESK_PHONE).at(place)
        }
        OfficeError::PhoneTwice(place) => Detailed::from(ApiError::DESK_PHONE_TWICE).at(place),
    }
}

/// The same for hours.
fn refused_hours(error: HoursError) -> Detailed {
    match error {
        HoursError::NoSuchZone => Detailed::from(ApiError::INVALID_ZONE).at(Place::field("zone")),
        HoursError::Opening(place) => Detailed::from(ApiError::INVALID_OPENING).at(place),
        HoursError::TooManyOpenings(place) => Detailed::from(ApiError::TOO_MANY_OPENINGS).at(place),
        HoursError::TooManyDays => {
            Detailed::from(ApiError::TOO_MANY_DAYS).at(Place::field("special"))
        }
        HoursError::DayTwice(place) => Detailed::from(ApiError::DAY_TWICE).at(place),
        HoursError::NotThere(place) => Detailed::from(ApiError::INVALID_HOURS).at(place),
        HoursError::ChangedElsewhere => Detailed::from(ApiError::HOURS_CHANGED),
    }
}

fn named(id: u32, name: &str) -> Value {
    json!({ "id": id, "name": name })
}

/// An office, and the one whose number emergency services see from now on. Null: there is no line.
fn without_route(NoRoute { id, name, shown }: &NoRoute) -> Value {
    let shown = shown.as_ref().map(|(id, name)| named(id.0, name));
    json!({ "id": id.0, "name": name, "shown": shown })
}

fn in_use_by(used: &Use) -> Value {
    let (kind, id) = match &used.user {
        User::Extension(number) => ("extension", json!(number)),
        User::Group(id) => ("group", json!(id)),
        User::Line(id) => ("line", json!(id)),
        User::Number(number) => ("number", json!(number)),
    };
    let why = match used.why {
        Why::Member => "member",
        Why::Then => "next",
        Why::Target => "target",
        Why::Hours => "hours",
        Why::Callback => "callback",
        Why::Line => "line",
        Why::MainNumber => "main_number",
        Why::Shown => "shown",
        Why::Office => "office",
        Why::DeskPhone => "desk_phone",
    };
    json!({ "kind": kind, "id": id, "name": used.name, "why": why })
}

impl IntoResponse for Detailed {
    fn into_response(self) -> Response {
        self.error.answer(self.error.message, &self.details)
    }
}

/// For every answer, whoever made it. Unless the answer says otherwise, it is not a page: a browser
/// that is led here must not guess otherwise, show it inside another site, or keep a copy.
pub fn protect(mut response: Response, only_https: bool) -> Response {
    let headers = response.headers_mut();
    if only_https {
        // A year. Without it, someone in between can answer the first request, which has no
        // encryption when a person types only the name of the site.
        let value = HeaderValue::from_static("max-age=31536000");
        headers.insert(STRICT_TRANSPORT_SECURITY, value);
    }
    for (name, value) in [
        // Several answers hold secrets.
        (CACHE_CONTROL, "no-store"),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (REFERRER_POLICY, "no-referrer"),
        // For search engines. They have to be let in to see it, so there must be no robots.txt that
        // keeps them out.
        (HeaderName::from_static("x-robots-tag"), "noindex"),
        // A page that opened this one in a window of its own cannot reach into it.
        (
            HeaderName::from_static("cross-origin-opener-policy"),
            "same-origin",
        ),
        (
            CONTENT_SECURITY_POLICY,
            "default-src 'none'; frame-ancestors 'none'",
        ),
    ] {
        headers
            .entry(name)
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

/// Gives every refusal the same shape, including those the HTTP library makes itself.
pub async fn shape_errors(response: Response) -> Response {
    let status = response.status();
    let is_error = status.is_client_error() || status.is_server_error();
    let is_ours = response
        .headers()
        .get(CONTENT_TYPE)
        .is_some_and(|kind| kind == "application/json");
    if is_error && !is_ours {
        ApiError::from_status(status).into_response()
    } else {
        response
    }
}
