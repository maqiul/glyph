//! 云端 OCR：百度、阿里云、腾讯云。

use std::collections::BTreeMap;
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::error::GlyphError;

type HmacSha256 = Hmac<Sha256>;

pub fn recognize_cloud(
    path: &Path,
    provider: &str,
    api_key: &str,
    secret_key: &str,
) -> Result<String, GlyphError> {
    let bytes = std::fs::read(path).map_err(GlyphError::from)?;
    let b64 = STANDARD.encode(bytes);
    recognize_cloud_base64(&b64, provider, api_key, secret_key)
}

pub fn recognize_cloud_base64(
    image_base64: &str,
    provider: &str,
    api_key: &str,
    secret_key: &str,
) -> Result<String, GlyphError> {
    if api_key.trim().is_empty() || secret_key.trim().is_empty() {
        return Err(GlyphError::Internal(
            "云端 OCR 未配置 API Key / Secret Key".into(),
        ));
    }
    match provider {
        "baidu" => baidu_ocr(image_base64, api_key, secret_key),
        "ali" => {
            let bytes = STANDARD
                .decode(image_base64)
                .map_err(|error| GlyphError::Internal(format!("base64 decode: {error}")))?;
            ali_ocr(&bytes, api_key, secret_key)
        }
        "tencent" => tencent_ocr(image_base64, api_key, secret_key),
        other => Err(GlyphError::Internal(format!("未知云端服务商: {other}"))),
    }
}

fn baidu_token(api_key: &str, secret_key: &str) -> Result<String, GlyphError> {
    let url = format!(
        "https://aip.baidubce.com/oauth/2.0/token?grant_type=client_credentials&client_id={}&client_secret={}",
        api_key, secret_key
    );
    let resp: Value = ureq::get(&url)
        .call()
        .map_err(|e| GlyphError::Internal(format!("百度 token 请求失败: {e}")))?
        .into_json()
        .map_err(|e| GlyphError::Internal(format!("百度 token 解析失败: {e}")))?;
    resp.get("access_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .ok_or_else(|| GlyphError::Internal(format!("百度取 token 失败: {resp}")))
}

fn baidu_ocr(image_b64: &str, api_key: &str, secret_key: &str) -> Result<String, GlyphError> {
    let token = baidu_token(api_key, secret_key)?;
    let url =
        format!("https://aip.baidubce.com/rest/2.0/ocr/v1/accurate_basic?access_token={token}");
    let resp: Value = ureq::post(&url)
        .send_form(&[("image", image_b64)])
        .map_err(|e| GlyphError::Internal(format!("百度 OCR 请求失败: {e}")))?
        .into_json()
        .map_err(|e| GlyphError::Internal(format!("百度 OCR 解析失败: {e}")))?;
    if let Some(code) = resp.get("error_code") {
        let message = resp.get("error_msg").and_then(Value::as_str).unwrap_or("");
        return Err(GlyphError::Internal(format!(
            "百度 OCR 错误 {code}: {message}"
        )));
    }
    let mut lines = Vec::new();
    if let Some(items) = resp.get("words_result").and_then(Value::as_array) {
        for item in items {
            if let Some(word) = item.get("words").and_then(Value::as_str) {
                let word = word.trim();
                if !word.is_empty() {
                    lines.push(word.to_string());
                }
            }
        }
    }
    Ok(lines.join("\n"))
}

fn ali_ocr(image: &[u8], access_key: &str, secret_key: &str) -> Result<String, GlyphError> {
    let host = "ocr-api.cn-hangzhou.aliyuncs.com";
    let date = Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string();
    let nonce = Uuid::new_v4().simple().to_string();
    let payload_hash = hex::encode(Sha256::digest(image));
    let headers = BTreeMap::from([
        ("content-type", "application/octet-stream".to_string()),
        ("host", host.to_string()),
        ("x-acs-action", "RecognizeAdvanced".to_string()),
        ("x-acs-content-sha256", payload_hash.clone()),
        ("x-acs-date", date.clone()),
        ("x-acs-signature-nonce", nonce.clone()),
        ("x-acs-version", "2021-07-07".to_string()),
    ]);
    let canonical_headers = headers
        .iter()
        .map(|(key, value)| format!("{key}:{value}\n"))
        .collect::<String>();
    let signed_headers = headers
        .keys()
        .map(|key| key.to_string())
        .collect::<Vec<_>>()
        .join(";");
    let canonical_request =
        format!("POST\n/\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}");
    let string_to_sign = format!(
        "ACS3-HMAC-SHA256\n{}",
        hex::encode(Sha256::digest(canonical_request.as_bytes()))
    );
    let signature = hex::encode(hmac_sha256(
        secret_key.as_bytes(),
        string_to_sign.as_bytes(),
    ));
    let authorization = format!(
        "ACS3-HMAC-SHA256 Credential={access_key},SignedHeaders={signed_headers},Signature={signature}"
    );
    let resp: Value = ureq::post("https://ocr-api.cn-hangzhou.aliyuncs.com/api/v1/ocr/advanced")
        .set("Authorization", &authorization)
        .set("Content-Type", "application/octet-stream")
        .set("Host", host)
        .set("x-acs-action", "RecognizeAdvanced")
        .set("x-acs-content-sha256", &payload_hash)
        .set("x-acs-date", &date)
        .set("x-acs-signature-nonce", &nonce)
        .set("x-acs-version", "2021-07-07")
        .send_bytes(image)
        .map_err(|error| GlyphError::Internal(format!("阿里 OCR 请求失败: {error}")))?
        .into_json()
        .map_err(|error| GlyphError::Internal(format!("阿里 OCR 解析失败: {error}")))?;
    if let Some(code) = resp.get("Code").and_then(Value::as_str) {
        let message = resp.get("Message").and_then(Value::as_str).unwrap_or("");
        return Err(GlyphError::Internal(format!(
            "阿里 OCR 错误 {code}: {message}"
        )));
    }
    let data = resp
        .get("Data")
        .and_then(Value::as_str)
        .ok_or_else(|| GlyphError::Internal("阿里 OCR 返回缺少 Data".into()))?;
    let data: Value = serde_json::from_str(data)
        .map_err(|error| GlyphError::Internal(format!("阿里 OCR Data 解析失败: {error}")))?;
    data.get("content")
        .and_then(Value::as_str)
        .map(|text| text.to_string())
        .ok_or_else(|| GlyphError::Internal("阿里 OCR 返回缺少 content".into()))
}

fn tencent_ocr(
    image_base64: &str,
    secret_id: &str,
    secret_key: &str,
) -> Result<String, GlyphError> {
    let host = "ocr.tencentcloudapi.com";
    let service = "ocr";
    let action = "GeneralBasicOCR";
    let version = "2018-11-19";
    let region = "ap-guangzhou";
    let timestamp = Utc::now().timestamp();
    let date = chrono::DateTime::from_timestamp(timestamp, 0)
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%d")
        .to_string();
    let body = json!({ "ImageBase64": image_base64 }).to_string();
    let payload_hash = hex::encode(Sha256::digest(body.as_bytes()));
    let canonical_headers = format!(
        "content-type:application/json\nhost:{host}\nx-tc-action:{action}\nx-tc-region:{region}\nx-tc-version:{version}\n"
    );
    let signed_headers = "content-type;host;x-tc-action;x-tc-region;x-tc-version";
    let canonical_request =
        format!("POST\n/\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}");
    let credential_scope = format!("{date}/{service}/tc3_request");
    let string_to_sign = format!(
        "TC3-HMAC-SHA256\n{timestamp}\n{credential_scope}\n{}",
        hex::encode(Sha256::digest(canonical_request.as_bytes()))
    );
    let date_key = hmac_sha256(format!("TC3{secret_key}").as_bytes(), date.as_bytes());
    let service_key = hmac_sha256(&date_key, service.as_bytes());
    let signing_key = hmac_sha256(&service_key, b"tc3_request");
    let signature = hex::encode(hmac_sha256(&signing_key, string_to_sign.as_bytes()));
    let authorization = format!(
        "TC3-HMAC-SHA256 Credential={secret_id}/{credential_scope}, SignedHeaders={signed_headers}, Signature={signature}"
    );
    let resp: Value = ureq::post("https://ocr.tencentcloudapi.com/")
        .set("Authorization", &authorization)
        .set("Content-Type", "application/json")
        .set("Host", host)
        .set("X-TC-Action", action)
        .set("X-TC-Region", region)
        .set("X-TC-Timestamp", &timestamp.to_string())
        .set("X-TC-Version", version)
        .send_string(&body)
        .map_err(|error| GlyphError::Internal(format!("腾讯 OCR 请求失败: {error}")))?
        .into_json()
        .map_err(|error| GlyphError::Internal(format!("腾讯 OCR 解析失败: {error}")))?;
    if let Some(error) = resp.get("Error") {
        return Err(GlyphError::Internal(format!("腾讯 OCR 错误: {error}")));
    }
    let mut lines = Vec::new();
    if let Some(items) = resp
        .get("Response")
        .and_then(|response| response.get("TextDetections"))
        .and_then(Value::as_array)
    {
        for item in items {
            if let Some(text) = item.get("DetectedText").and_then(Value::as_str) {
                let text = text.trim();
                if !text.is_empty() {
                    lines.push(text.to_string());
                }
            }
        }
    }
    Ok(lines.join("\n"))
}

fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    HmacSha256::new_from_slice(key)
        .expect("HMAC accepts any key length")
        .chain_update(message)
        .finalize()
        .into_bytes()
        .into()
}
