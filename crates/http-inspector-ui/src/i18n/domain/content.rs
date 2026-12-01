//! Body decode, image, storage gap, content notice, and format error text.

use http_inspector_app::content::decode::DecodeError;
use http_inspector_app::content::image::ImageError;
use http_inspector_app::exchange::BodyLifecycle;
use http_inspector_app::storage::{RangePlan, StoreGap, StoredBody};

use crate::i18n::Language;

#[must_use]
pub(crate) fn decode_error(lang: Language, error: &DecodeError) -> String {
    match error {
        DecodeError::TooManyLayers => lang
            .pick(
                "Too many Content-Encoding layers to preview safely.",
                "Content-Encoding 중첩이 너무 많아 안전하게 미리볼 수 없습니다.",
            )
            .to_owned(),
        DecodeError::UnsupportedEncoding { encoding } => match lang {
            Language::English => format!(
                "Unsupported Content-Encoding: {encoding:?}. Raw bytes are retained in the full log."
            ),
            Language::Korean => format!(
                "지원하지 않는 Content-Encoding입니다({encoding:?}). 원본 바이트는 전체 로그에 보관됩니다."
            ),
        },
        DecodeError::Init { source } | DecodeError::PrefixDecompress(source) => match lang {
            Language::English => format!("Could not decompress the body: {source}"),
            Language::Korean => format!("본문 압축을 해제하지 못했습니다: {source}"),
        },
        DecodeError::Decompress { encodings, source } => {
            let names = encodings.join(", ");
            match lang {
                Language::English => format!("Could not decompress the body ({names}): {source}"),
                Language::Korean => format!("본문 압축({names})을 해제하지 못했습니다: {source}"),
            }
        }
        DecodeError::LimitExceeded { limit } => {
            let mib = limit / (1024 * 1024);
            match lang {
                Language::English => format!("The decompressed body is larger than {mib} MiB."),
                Language::Korean => format!("압축을 해제한 본문이 {mib} MiB를 초과합니다."),
            }
        }
    }
}

#[must_use]
pub(crate) fn image_error(lang: Language, error: &ImageError) -> String {
    match error {
        ImageError::TooLarge { width, height } => match lang {
            Language::English => format!(
                "The image is {width}×{height} px, larger than the 8192 px per side or 16 megapixel preview limit."
            ),
            Language::Korean => format!(
                "이미지 크기가 {width}×{height} px로 미리보기 한도(한 변 8192 px 또는 1,600만 화소)를 초과합니다."
            ),
        },
        ImageError::TooComplex => lang
            .pick(
                "The SVG has too many elements or nesting levels after expanding <use> references, or a <use> reference cycle.",
                "SVG에 <use> 참조 확장 후 요소나 중첩이 너무 많거나 순환 참조가 있습니다.",
            )
            .to_owned(),
        ImageError::Invalid(format, message) => match lang {
            Language::English => format!("The body is not a valid {} image: {message}", format.name()),
            Language::Korean => format!("올바른 {} 이미지가 아닙니다: {message}", format.name()),
        },
    }
}

/// English store-gap reason string embedded into [`http_inspector_app::content::view::BodyCoverage::StorePartial`]
/// so the content crate's notice formatter and `localize_content_notice` share one vocabulary.
#[must_use]
pub(crate) const fn store_gap_notice_reason(gap: StoreGap) -> &'static str {
    store_gap(Language::English, gap)
}

#[must_use]
pub(crate) const fn store_gap(lang: Language, gap: StoreGap) -> &'static str {
    match gap {
        StoreGap::QueueFull => lang.pick(
            "the body store queue was full",
            "본문 저장소 대기열이 가득 찼습니다",
        ),
        StoreGap::SessionLimit => lang.pick(
            "the body store reached its session limit",
            "본문 저장소가 세션 한도에 도달했습니다",
        ),
        StoreGap::LowDiskSpace => lang.pick(
            "free disk space was below the minimum",
            "디스크 여유 공간이 최소 기준 미만입니다",
        ),
        StoreGap::WriteFailed => lang.pick(
            "writing to the body store failed",
            "본문 저장소 쓰기에 실패했습니다",
        ),
        StoreGap::StoreClosed => lang.pick("the body store was closed", "본문 저장소가 닫혔습니다"),
    }
}

#[must_use]
pub(crate) fn stored_body_incomplete_reason(lang: Language, stored: &StoredBody) -> Option<String> {
    if let Some(gap) = stored.gap() {
        let reason = store_gap(lang, gap);
        return Some(match lang {
            Language::English => format!("Later bytes are missing because {reason}."),
            Language::Korean => format!("뒤쪽 바이트가 누락되었습니다({reason})."),
        });
    }
    match stored.lifecycle() {
        BodyLifecycle::Complete => None,
        BodyLifecycle::Streaming => Some(
            lang.pick(
                "The body is still being received.",
                "본문을 아직 수신 중입니다.",
            )
            .to_owned(),
        ),
        BodyLifecycle::Interrupted => Some(
            lang.pick(
                "The sender stopped before the body ended.",
                "본문이 끝나기 전에 송신 측 연결이 중단되었습니다.",
            )
            .to_owned(),
        ),
        BodyLifecycle::Cancelled => Some(
            lang.pick(
                "The receiver stopped reading before the body ended.",
                "본문이 끝나기 전에 수신 측에서 읽기를 중단했습니다.",
            )
            .to_owned(),
        ),
    }
}

#[must_use]
pub(crate) fn range_plan_incomplete_reason(lang: Language, plan: &RangePlan) -> Option<String> {
    const LISTED_GAPS: usize = 5;
    let mut reasons = Vec::new();
    let gaps = plan.gaps();
    if !gaps.is_empty() {
        let mut listed: Vec<String> = gaps
            .iter()
            .take(LISTED_GAPS)
            .map(|(first, last)| format!("{first}-{last}"))
            .collect();
        if gaps.len() > LISTED_GAPS {
            let more = gaps.len() - LISTED_GAPS;
            listed.push(match lang {
                Language::English => format!("and {more} more"),
                Language::Korean => format!("외 {more}개 구간"),
            });
        }
        reasons.push(match lang {
            Language::English => format!("Bytes {} were not captured.", listed.join(", ")),
            Language::Korean => format!("{} 바이트 구간이 캡처되지 않았습니다.", listed.join(", ")),
        });
    }
    if plan.total().is_none() {
        reasons.push(
            lang.pick(
                "The server did not send the total length.",
                "서버가 전체 길이를 보내지 않았습니다.",
            )
            .to_owned(),
        );
    }
    if plan.streaming() > 0 {
        let count = plan.streaming();
        reasons.push(match lang {
            Language::English => {
                if count == 1 {
                    "1 matching response is still being received.".to_owned()
                } else {
                    format!("{count} matching responses are still being received.")
                }
            }
            Language::Korean => format!("일치하는 응답 {count}건이 아직 수신 중입니다."),
        });
    }
    (!reasons.is_empty()).then(|| reasons.join(" "))
}

/// Translates body decode/format/image notes produced by domain crates into the active UI language.
#[must_use]
pub(crate) fn localize_content_notice(lang: Language, raw: &str) -> String {
    match lang {
        Language::English => raw.to_owned(),
        Language::Korean => localize_content_notice_ko(raw),
    }
}

fn localize_content_notice_ko(raw: &str) -> String {
    let detail_text = Language::Korean.detail();
    if let Some(translated) = localize_coverage_notice_ko(raw, detail_text) {
        return translated;
    }
    if let Some(translated) = localize_encoding_notice_ko(raw, detail_text) {
        return translated;
    }
    if let Some(rest) = raw.strip_prefix("Source map: ")
        && let Some(url) = rest.strip_suffix(" (not fetched).")
    {
        let url = if url == "inline data: URL" {
            "인라인 data: URL"
        } else {
            url
        };
        return format!("소스 맵: {url} (가져오지 않음).");
    }
    if raw
        == "Incomplete or invalid CSS; showing the available prefix. CSS property values are not validated."
    {
        return detail_text.notice_css_incomplete.to_owned();
    }
    if let Some(rest) = raw.strip_prefix("XML is incomplete (")
        && let Some(reason) = rest.strip_suffix("); showing the part read so far.")
    {
        let reason = localize_format_reason_ko(reason);
        return format!("XML이 불완전합니다({reason}). 지금까지 읽은 부분만 표시합니다.");
    }
    if let Some(rest) =
        raw.strip_prefix("The script preview is incomplete: it ends inside an unfinished ")
        && let Some(unfinished) = rest.strip_suffix(". Formatted up to where it ends.")
    {
        let kind = localize_js_unfinished_ko(unfinished);
        return format!(
            "스크립트 미리보기가 불완전합니다({kind} 중간에서 끝남). 끝부분까지만 서식을 적용했습니다."
        );
    }
    if let Some(rest) = raw.strip_prefix("Showing raw text: could not format as ") {
        let trimmed = rest.strip_suffix('.').unwrap_or(rest);
        if let Some((label, reason)) = trimmed.split_once(": ") {
            let label = localize_format_label_ko(label);
            let reason = localize_format_reason_ko(reason);
            return format!("원문으로 표시: {label} 서식을 적용하지 못했습니다({reason}).");
        }
        return format!("원문으로 표시: 서식을 적용하지 못했습니다({trimmed}).");
    }
    if let Some(translated) = localize_image_note_ko(raw) {
        return translated;
    }
    if let Some(translated) = localize_decode_unavailable_ko(raw) {
        return translated;
    }
    raw.to_owned()
}

fn localize_coverage_notice_ko(
    raw: &str,
    detail_text: &crate::i18n::detail::DetailText,
) -> Option<String> {
    if raw == "first 8 KiB of retained bytes" {
        return Some(detail_text.notice_first_8kib_retained.to_owned());
    }
    if let Some(rest) = raw.strip_prefix("first ")
        && let Some(limit) = rest.strip_suffix(" of retained bytes")
    {
        return Some(format!("보관된 바이트의 처음 {limit}"));
    }
    if let Some(rest) = raw.strip_prefix("Showing the first ") {
        if let Some(kib) = rest.strip_suffix(" KiB captured") {
            return Some(format!("캡처된 처음 {kib} KiB 표시"));
        }
        if let Some(limit) = rest.strip_suffix("; the body is larger") {
            return Some(format!("표시 상한으로 처음 {limit}만 표시"));
        }
    }
    if raw == "Still receiving; showing what arrived" {
        return Some("수신 중이며 지금까지 도착한 내용 표시".to_owned());
    }
    if raw == "Ended early; showing what arrived" {
        return Some("중간에 종료되어 지금까지 도착한 내용 표시".to_owned());
    }
    if raw == "Showing only what the body store kept" {
        return Some(detail_text.notice_store_partial.to_owned());
    }
    if let Some(reason) = raw.strip_prefix("Showing what the body store kept: ") {
        let translated = localize_store_gap_ko(reason);
        return Some(format!(
            "{}: {translated}",
            detail_text.notice_store_partial
        ));
    }
    None
}

fn localize_encoding_notice_ko(
    raw: &str,
    detail_text: &crate::i18n::detail::DetailText,
) -> Option<String> {
    let rest = raw.strip_prefix("Content-Encoding: ")?;
    let (names, detail) = rest.split_once(" · ")?;
    let translated_detail = match detail {
        "first 8 KiB of decoded bytes" => detail_text.notice_first_8kib_decoded.to_owned(),
        "complete decoded preview" => detail_text.notice_complete_decoded.to_owned(),
        "decoded prefix; compressed capture is incomplete" => {
            detail_text.notice_incomplete_decoded.to_owned()
        }
        other => {
            if let Some(rest) = other.strip_prefix("first ")
                && let Some(limit) = rest.strip_suffix(" of decoded bytes")
            {
                format!("디코딩된 바이트의 처음 {limit}")
            } else {
                other.to_owned()
            }
        }
    };
    Some(format!("Content-Encoding: {names} · {translated_detail}"))
}

fn localize_store_gap_ko(reason: &str) -> &str {
    for gap in [
        StoreGap::QueueFull,
        StoreGap::SessionLimit,
        StoreGap::LowDiskSpace,
        StoreGap::WriteFailed,
        StoreGap::StoreClosed,
    ] {
        if reason == store_gap(Language::English, gap) {
            return store_gap(Language::Korean, gap);
        }
    }
    reason
}

fn localize_js_unfinished_ko(unfinished: &str) -> &str {
    match unfinished {
        "block or object" => "블록 또는 객체",
        "parenthesis" => "괄호",
        "array or index" => "배열 또는 인덱스",
        "comment" => "주석",
        "regular expression" => "정규식",
        "string" => "문자열",
        "template literal" => "템플릿 리터럴",
        other => other,
    }
}

fn localize_format_label_ko(label: &str) -> &str {
    match label {
        "Form" => "폼",
        "Text" => "텍스트",
        other => other,
    }
}

fn localize_format_reason_ko(reason: &str) -> String {
    match reason {
        "JSON preview nesting exceeds 64 levels" => {
            return "JSON 미리보기 중첩이 64단계를 초과했습니다".to_owned();
        }
        "unexpected data after JSON value" => {
            return "JSON 값 뒤에 예상치 못한 데이터가 있습니다".to_owned();
        }
        "invalid JSON offset" => return "잘못된 JSON 오프셋입니다".to_owned(),
        "unfinished JSON value" => return "완성되지 않은 JSON 값입니다".to_owned(),
        "invalid JSON whitespace" => return "잘못된 JSON 공백입니다".to_owned(),
        "unexpected JSON token" => return "예상치 못한 JSON 토큰입니다".to_owned(),
        "invalid JSON value" => return "잘못된 JSON 값입니다".to_owned(),
        "invalid JSON span" => return "잘못된 JSON 범위입니다".to_owned(),
        "missing JSON node" => return "누락된 JSON 노드입니다".to_owned(),
        "expected JSON key" => return "JSON 키가 필요합니다".to_owned(),
        "expected comma or closing bracket" => {
            return "쉼표 또는 닫는 괄호가 필요합니다".to_owned();
        }
        "no tags found" => return "태그를 찾을 수 없습니다".to_owned(),
        "no elements found" => return "요소를 찾을 수 없습니다".to_owned(),
        _ => {}
    }
    if let Some(rest) = reason.strip_prefix("more than ")
        && let Some(nodes) = rest.strip_suffix(" nodes")
    {
        return format!("노드가 {nodes}개를 초과했습니다");
    }
    if let Some(rest) = reason.strip_prefix("nested deeper than ")
        && let Some(depth) = rest.strip_suffix(" elements")
    {
        return format!("요소 중첩이 {depth}단계를 초과했습니다");
    }
    if let Some(rest) = reason.strip_prefix('<')
        && let Some(name) = rest.strip_suffix("> is not closed")
    {
        return format!("<{name}> 태그가 닫히지 않았습니다");
    }
    if let Some(offset) = reason.strip_prefix("unterminated regular expression at byte ") {
        return format!("{offset}바이트에서 닫히지 않은 정규식");
    }
    if let Some(offset) = reason.strip_prefix("unterminated string at byte ") {
        return format!("{offset}바이트에서 닫히지 않은 문자열");
    }
    if let Some(rest) = reason.strip_prefix("unbalanced ")
        && let Some((bracket, offset)) = rest.rsplit_once(" at byte ")
    {
        return format!("{offset}바이트에서 짝이 맞지 않는 {bracket}");
    }
    if let Some(rest) = reason.strip_prefix("unexpected word ")
        && let Some((word, offset)) = rest.rsplit_once(" at byte ")
    {
        return format!("{offset}바이트에서 예상치 못한 토큰 {word}");
    }
    if let Some(rest) = reason.strip_prefix("unexpected ")
        && let Some((found, offset)) = rest.rsplit_once(" at byte ")
    {
        return format!("{offset}바이트에서 예상치 못한 문자 {found}");
    }
    if let Some(rest) = reason.strip_prefix("tree limit exceeded (")
        && let Some(inner) = rest.strip_suffix(" nodes)")
        && let Some((depth, nodes)) = inner.split_once(" levels, ")
    {
        return format!("트리 한도를 초과했습니다(깊이 {depth}, 노드 {nodes})");
    }
    if let Some((source, offset)) = reason.rsplit_once(" at byte ") {
        return format!("{offset}바이트에서 구문 오류({source})");
    }
    reason.to_owned()
}

fn localize_image_note_ko(raw: &str) -> Option<String> {
    let detail = Language::Korean.detail();
    if raw == "text is not drawn; use Source to read it" {
        return Some(detail.svg_text_note.to_owned());
    }
    if raw == "embedded images and foreign content are not loaded" {
        return Some(detail.svg_external_note.to_owned());
    }
    if let Some(rest) = raw.strip_prefix("drawn scaled down from ") {
        return Some(format!("{rest}에서 축소하여 표시"));
    }
    if let Some(rest) = raw.strip_prefix("more than ")
        && let Some(frames) = rest.strip_suffix(" frames, first frame shown")
    {
        return Some(format!("{frames}프레임 초과, 첫 프레임만 표시"));
    }
    if let Some(frames) = raw.strip_suffix(" frames, first frame shown") {
        return Some(format!("{frames}프레임 중 첫 프레임 표시"));
    }
    None
}

fn localize_decode_unavailable_ko(raw: &str) -> Option<String> {
    let lang = Language::Korean;
    if raw == "Too many Content-Encoding layers to preview safely." {
        return Some(decode_error(lang, &DecodeError::TooManyLayers));
    }
    if let Some(rest) = raw.strip_prefix("Unsupported Content-Encoding: ")
        && let Some(encoding) = rest.strip_suffix(". Raw bytes are retained in the full log.")
    {
        return Some(format!(
            "지원하지 않는 Content-Encoding입니다({encoding}). 원본 바이트는 전체 로그에 보관됩니다."
        ));
    }
    if let Some(rest) = raw.strip_prefix("Could not decompress preview (")
        && let Some((names, detail)) = rest.split_once("): ")
    {
        if let Some(error) = detail.strip_suffix(
            ". The captured data may be incomplete, invalid, or exceed preview limits.",
        ) {
            return Some(format!(
                "미리보기 압축({names})을 해제하지 못했습니다: {error}. 캡처된 데이터가 불완전하거나 잘못되었거나 미리보기 한도를 초과했을 수 있습니다."
            ));
        }
        return Some(format!(
            "미리보기 압축({names})을 해제하지 못했습니다: {detail}"
        ));
    }
    if let Some(rest) = raw.strip_prefix("Could not decompress preview: ") {
        return Some(format!("미리보기 압축을 해제하지 못했습니다: {rest}"));
    }
    if let Some(rest) = raw.strip_prefix("Could not decompress the body (")
        && let Some((names, source)) = rest.split_once("): ")
    {
        return Some(format!(
            "본문 압축({names})을 해제하지 못했습니다: {source}"
        ));
    }
    if let Some(source) = raw.strip_prefix("Could not decompress the body: ") {
        return Some(format!("본문 압축을 해제하지 못했습니다: {source}"));
    }
    if let Some(rest) = raw.strip_prefix("The decompressed body is larger than ")
        && let Some(mib) = rest.strip_suffix(" MiB.")
    {
        return Some(format!("압축을 해제한 본문이 {mib} MiB를 초과합니다."));
    }
    None
}

/// Translates [`http_inspector_app::content::format::FormatError`] into the active UI language.
#[must_use]
pub(crate) fn format_error(
    lang: Language,
    error: &http_inspector_app::content::format::FormatError,
) -> String {
    let raw = error.to_string();
    match lang {
        Language::English => raw,
        Language::Korean => localize_format_reason_ko(&raw),
    }
}
