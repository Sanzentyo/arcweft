//! JSON-RPC messages shared by the MCP adapter and client. Framing, timeouts
//! and subprocess ownership belong to the host.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};
use thiserror::Error;

/// External MCP version negotiated by both sides of the stdio connection.
pub const PROTOCOL_VERSION: &str = "2024-11-05";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Implementation {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeRequest {
    pub protocol_version: String,
    pub client_info: Implementation,
    pub capabilities: Map<String, Value>,
}

impl Default for InitializeRequest {
    fn default() -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION.into(),
            client_info: Implementation {
                name: "arcweft-agent-mcp-client".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            capabilities: Map::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    pub protocol_version: String,
    pub server_info: Implementation,
    pub capabilities: Map<String, Value>,
}

impl InitializeResult {
    pub fn arcweft() -> Self {
        Self {
            protocol_version: PROTOCOL_VERSION.into(),
            server_info: Implementation {
                name: "arcweft-agent".into(),
                version: env!("CARGO_PKG_VERSION").into(),
            },
            capabilities: ["resources", "tools"]
                .into_iter()
                .map(|name| (name.to_owned(), Value::Object(Map::new())))
                .collect(),
        }
    }
}

/// A string or integral MCP identifier. A missing ID denotes a notification.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct RequestId(Value);

impl From<u64> for RequestId {
    fn from(value: u64) -> Self {
        Self(value.into())
    }
}

impl TryFrom<Value> for RequestId {
    type Error = &'static str;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        if value.is_string() || value.is_i64() || value.is_u64() {
            Ok(Self(value))
        } else {
            Err("MCP request ID must be a string or integer")
        }
    }
}

/// Error details returned by a remote MCP endpoint.
#[derive(Debug, Error, Serialize, Deserialize, PartialEq)]
#[error("MCP error {code}: {message}")]
pub struct RpcError {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl RpcError {
    #[must_use]
    pub fn invalid_params(reason: impl std::fmt::Display) -> Self {
        Self {
            code: -32602,
            message: reason.to_string(),
            data: None,
        }
    }

    #[must_use]
    pub fn internal(reason: impl std::fmt::Display) -> Self {
        Self {
            code: -32603,
            message: reason.to_string(),
            data: None,
        }
    }
}

/// A decoded MCP message. Replies carry exactly one outcome.
#[derive(Debug, Deserialize, PartialEq)]
#[serde(try_from = "Envelope")]
pub enum Message {
    Request {
        id: RequestId,
        method: String,
        params: Value,
    },
    Notification {
        method: String,
        params: Value,
    },
    Reply {
        id: RequestId,
        outcome: Result<Value, RpcError>,
    },
}

#[derive(Deserialize)]
enum Version {
    #[serde(rename = "2.0")]
    JsonRpc,
}

// Serde's default Option handling merges null and absence. In particular,
// an explicit null ID is invalid and must not turn a request into a notification.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct Envelope {
    #[serde(rename = "jsonrpc")]
    _version: Version,
    #[serde(default, deserialize_with = "present")]
    id: Option<RequestId>,
    #[serde(default, deserialize_with = "present")]
    method: Option<String>,
    #[serde(default, deserialize_with = "present")]
    params: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    result: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "present")]
    error: Option<RpcError>,
}

impl TryFrom<Envelope> for Message {
    type Error = &'static str;

    fn try_from(envelope: Envelope) -> Result<Self, Self::Error> {
        let Envelope {
            id,
            method,
            params,
            result,
            error,
            ..
        } = envelope;
        match (id, method, params, result, error) {
            (id, Some(method), params, None, None) => {
                let params = Value::Object(params.unwrap_or_default());
                Ok(match id {
                    Some(id) => Self::Request { id, method, params },
                    None => Self::Notification { method, params },
                })
            }
            (Some(id), None, None, Some(result), None) => Ok(Self::Reply {
                id,
                outcome: Ok(Value::Object(result)),
            }),
            (Some(id), None, None, None, Some(error)) => Ok(Self::Reply {
                id,
                outcome: Err(error),
            }),
            _ => Err("invalid MCP request, notification or reply"),
        }
    }
}

/// A single outstanding request may receive notifications before its reply.
#[derive(Debug, Error, PartialEq)]
pub enum ReplyError {
    #[error("unexpected peer request")]
    PeerRequest,
    #[error("unexpected response ID {found:?}, expected {expected}")]
    RequestId { expected: u64, found: RequestId },
    #[error(transparent)]
    Remote(#[from] RpcError),
}

impl Message {
    /// Correlates a reply to a locally issued request. Only a notification
    /// can leave the same request outstanding.
    pub fn reply_to(self, expected: u64) -> Result<Option<Value>, ReplyError> {
        match self {
            Self::Notification { .. } => Ok(None),
            Self::Request { .. } => Err(ReplyError::PeerRequest),
            Self::Reply { id, outcome } => {
                if id != RequestId::from(expected) {
                    return Err(ReplyError::RequestId {
                        expected,
                        found: id,
                    });
                }
                Ok(Some(outcome?))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_notifications_leave_a_request_pending() {
        for body in [
            json!({"jsonrpc":"2.0","method":"notifications/message"}),
            json!({"jsonrpc":"2.0","method":"notifications/progress","params":{"progress":3}}),
        ] {
            let message = serde_json::from_value::<Message>(body).unwrap();
            assert_eq!(message.reply_to(7), Ok(None));
        }

        let reply =
            serde_json::from_value::<Message>(json!({"jsonrpc":"2.0","id":7,"result":{"ok":true}}))
                .unwrap();
        assert_eq!(reply.reply_to(7), Ok(Some(json!({"ok":true}))));
        let failure = serde_json::from_value::<Message>(json!({
            "jsonrpc":"2.0","id":7,"error":{"code":-32602,"message":"invalid","data":{"field":"entry"}}
        })).unwrap();
        assert!(
            matches!(failure.reply_to(7), Err(ReplyError::Remote(RpcError { code:-32602, data: Some(data), .. })) if data["field"] == "entry")
        );

        for id in [json!(8), json!("7"), json!(-1)] {
            let reply =
                serde_json::from_value::<Message>(json!({"jsonrpc":"2.0","id":id,"result":{}}))
                    .unwrap();
            assert!(
                matches!(reply.reply_to(7), Err(ReplyError::RequestId { expected:7, found }) if serde_json::to_value(&found).unwrap() == id)
            );
        }
    }

    #[test]
    fn ambiguous_or_unidentified_replies_cannot_become_notifications() {
        for frame in [
            json!({"id":1,"result":{}}),
            json!({"jsonrpc":"1.0","id":1,"result":{}}),
            json!({"jsonrpc":"2.0","id":1,"result":{},"error":{"code":-1,"message":"failed"}}),
            json!({"jsonrpc":"2.0","method":"notifications/message","result":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/message","id":null}),
            json!({"jsonrpc":"2.0","id":1.5,"method":"tools/list"}),
            json!({"jsonrpc":"2.0","result":{}}),
            json!({"jsonrpc":"2.0","error":null}),
            json!({"jsonrpc":"2.0","id":1}),
        ] {
            assert!(
                serde_json::from_value::<Message>(frame.clone()).is_err(),
                "{frame}"
            );
        }
        let peer =
            serde_json::from_value::<Message>(json!({"jsonrpc":"2.0","id":7,"method":"ping"}))
                .unwrap();
        assert_eq!(peer.reply_to(7), Err(ReplyError::PeerRequest));
    }
}
