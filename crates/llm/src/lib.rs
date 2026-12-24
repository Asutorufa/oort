//! Pure-HTTP Rust LLM API clients for OpenAI, Gemini, and Anthropic.
//!
//! Designed as a standalone foundation crate for LLM agents, supporting:
//! - Non-streaming and SSE streaming responses across all providers
//! - Tool / function calling (including streamed JSON argument assembly)
//! - Extended thinking / reasoning tokens and signatures
//! - Multimodal image inputs
//! - Deterministic serialization and provider-specific prompt prefix caching

pub mod anthropic;
pub mod canonical;
pub mod client;
pub mod error;
pub mod gateway;
pub mod gemini;
mod http;
pub mod kimi_formula;
pub mod models;
pub mod openai;
pub mod openai_responses;
pub mod router;
pub mod sse;
mod thinking;
pub mod types;
pub mod vendor;

pub use anthropic::AnthropicClient;
pub use client::{ChatStream, LlmClient, Provider, collect_stream};
pub use error::Error;
pub use gateway::{
    AiGatewayConfig, AiGatewayMode, AiGatewayResponseMeta, CloudflareAiGatewayClient, GatewayTarget,
};
pub use gemini::GeminiClient;
pub use kimi_formula::{FormulaFiberResult, KimiFormulaClient};
pub use models::{ModelInfo, WireProtocol};
pub use openai::{CompletionRequest, OpenAIClient};
pub use openai_responses::OpenAIResponsesClient;
pub use router::RoutedClient;
pub use thinking::{ThinkingOptions, ThinkingSent};
pub use types::{
    CacheBreakpoint, CacheTtl, ChatRequest, ChatResponse, Citation, ClientIdentity, ContentPart,
    DocumentSource, FileSearchToolConfig, ImageSource, Message, PromptCacheConfig, ReasoningEffort,
    RemoteMcpToolConfig, RetrievalToolConfig, Role, ServerToolConfig, StopReason, StreamCollector,
    StreamEvent, ThinkingConfig, ToolCall, ToolChoice, ToolDefinition, ToolResult, UiCallPayload,
    Usage, Vendor, WebSearchToolConfig, XSearchToolConfig, extract_domain, is_text_media_type,
};
pub use vendor::{AuthStyle, ProviderOptions, ServiceTier};

#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod prefix_cache_tests;
#[cfg(test)]
mod reasoning_tests;
#[cfg(test)]
mod server_tools_tests;
#[cfg(test)]
mod title_tests;
#[cfg(test)]
mod tool_images_tests;
#[cfg(test)]
mod vendor_tests;
