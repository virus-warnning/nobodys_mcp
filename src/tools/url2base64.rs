use super::{ToolContext, error_result, text_result};
use base64::Engine;
use rmcp::model::CallToolResult;

#[derive(serde::Deserialize)]
pub struct Url2Base64Input {
    pub url: String,
}

pub async fn handle(ctx: &ToolContext, input: &Url2Base64Input) -> CallToolResult {
    let url = &input.url;

    if url.trim().is_empty() {
        return error_result("URL must not be empty".to_string());
    }

    // Basic validation: must start with http:// or https://
    if !url.starts_with("http://") && !url.starts_with("https://") {
        return error_result(
            "URL must start with http:// or https://".to_string(),
        );
    }

    let response = match ctx
        .http
        .get(url)
        .header(
            "User-Agent",
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36",
        )
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8",
        )
        .header("Accept-Language", "zh-TW,zh;q=0.9,en;q=0.8")
        .header("Accept-Encoding", "gzip, deflate, br")
        .header("Sec-Fetch-Dest", "document")
        .header("Sec-Fetch-Mode", "navigate")
        .header("Sec-Fetch-Site", "none")
        .header("Upgrade-Insecure-Requests", "1")
        .header("Connection", "keep-alive")
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(e) => return error_result(format!("Failed to fetch URL: {e}")),
    };

    if !response.status().is_success() {
        let status = response.status();
        return error_result(format!("Server returned status {status}"));
    }

    let bytes = match response.bytes().await {
        Ok(bytes) => bytes,
        Err(e) => return error_result(format!("Failed to read response body: {e}")),
    };

    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);

    text_result(encoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_invalid_url() {
        let ctx = ToolContext::new("nobodys_mcp".into(), "0.1.0".into());
        let input = Url2Base64Input {
            url: "ftp://example.com".to_string(),
        };
        let result = handle(&ctx, &input).await;
        assert!(result.is_error.unwrap());
    }

    #[tokio::test]
    async fn test_empty_url() {
        let ctx = ToolContext::new("nobodys_mcp".into(), "0.1.0".into());
        let input = Url2Base64Input {
            url: "   ".to_string(),
        };
        let result = handle(&ctx, &input).await;
        assert!(result.is_error.unwrap());
    }
}
