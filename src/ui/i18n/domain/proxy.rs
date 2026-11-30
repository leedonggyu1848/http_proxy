//! Proxy, port, HTTPS, CA trust, browser launch, and terminal error text.

use std::io;

use http_inspector_core::https::{CaTrustError, HttpsSetupError};
use http_inspector_core::interception::{StartError, StopError};
use http_inspector_core::launcher::BrowserLaunchError;
use http_inspector_core::settings::port::{PortError, PortSaveError, ProxyPort};
use http_inspector_core::terminal::TerminalError;

use crate::ui::i18n::Language;

#[must_use]
pub(crate) const fn ca_trust_store_description(lang: Language) -> &'static str {
    #[cfg(target_os = "macos")]
    {
        lang.pick(
            "Chrome/Safari (login keychain)",
            "Chrome/Safari (로그인 키체인)",
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        lang.pick(
            "Chrome/Chromium (current user)",
            "Chrome/Chromium (현재 사용자)",
        )
    }
}

#[must_use]
pub(crate) fn port_error(lang: Language, error: &PortError) -> String {
    match error {
        PortError::Empty => match lang {
            Language::English => "Enter a port number, or 0 to pick a free port.".to_owned(),
            Language::Korean => {
                "포트 번호를 입력하거나, 빈 포트를 자동 선택하려면 0을 입력하세요.".to_owned()
            }
        },
        PortError::Invalid(raw) => match lang {
            Language::English => {
                format!(
                    "\"{raw}\" is not a port. Enter a number from 0 to 65535 (0 picks a free port)."
                )
            }
            Language::Korean => {
                format!(
                    "\"{raw}\"은(는) 유효한 포트가 아닙니다. 0부터 65535 사이의 숫자를 입력하세요 (0은 자동 선택)."
                )
            }
        },
    }
}

#[must_use]
pub(crate) fn port_save_error(lang: Language, error: &PortSaveError) -> String {
    match error {
        PortSaveError::SettingsDirectoryUnavailable => match lang {
            Language::English => {
                "The port could not be saved because the application settings directory is unavailable."
                    .to_owned()
            }
            Language::Korean => {
                "앱 설정 폴더를 찾을 수 없어 포트를 저장하지 못했습니다.".to_owned()
            }
        },
        PortSaveError::Save(source) => match lang {
            Language::English => {
                format!("The proxy started, but the port could not be saved: {source}")
            }
            Language::Korean => {
                format!("프록시는 시작되었지만 포트를 저장하지 못했습니다: {source}")
            }
        },
    }
}

#[must_use]
pub(crate) fn start_error(lang: Language, error: &StartError, port: ProxyPort) -> String {
    match error {
        StartError::Bind(source) if source.kind() == io::ErrorKind::AddrInUse => match lang {
            Language::English => {
                format!(
                    "Port {port} is already in use. Enter another port or 0 to pick a free port."
                )
            }
            Language::Korean => {
                format!(
                    "포트 {port}이(가) 이미 사용 중입니다. 다른 포트를 입력하거나 0을 입력해 빈 포트를 선택하세요."
                )
            }
        },
        StartError::Bind(source) if source.kind() == io::ErrorKind::PermissionDenied => {
            match lang {
                Language::English => {
                    format!("Permission denied for port {port}. Use a port above 1023 or 0.")
                }
                Language::Korean => {
                    format!(
                        "포트 {port}에 대한 권한이 없습니다. 1024 이상의 포트나 0을 사용하세요."
                    )
                }
            }
        }
        StartError::Bind(source) => match lang {
            Language::English => format!("Could not listen on port {port}: {source}"),
            Language::Korean => format!("포트 {port}에서 수신 대기할 수 없습니다: {source}"),
        },
        StartError::ConfigureListener(source) => match lang {
            Language::English => format!("Failed to configure the proxy listener: {source}"),
            Language::Korean => format!("프록시 리스너 설정에 실패했습니다: {source}"),
        },
        StartError::LocalAddress(source) => match lang {
            Language::English => format!("Failed to read the proxy listener address: {source}"),
            Language::Korean => format!("프록시 리스너 주소를 읽지 못했습니다: {source}"),
        },
        StartError::Runtime(source) => match lang {
            Language::English => format!("Failed to create the Tokio runtime: {source}"),
            Language::Korean => format!("Tokio 런타임 생성에 실패했습니다: {source}"),
        },
        StartError::Thread(source) => match lang {
            Language::English => format!("Failed to create the proxy thread: {source}"),
            Language::Korean => format!("프록시 스레드 생성에 실패했습니다: {source}"),
        },
        StartError::Https(https_error) => match lang {
            Language::English => {
                format!(
                    "Failed to prepare HTTPS inspection: {}",
                    https_setup_error(lang, https_error)
                )
            }
            Language::Korean => {
                format!(
                    "HTTPS 복호화 준비에 실패했습니다: {}",
                    https_setup_error(lang, https_error)
                )
            }
        },
    }
}

#[must_use]
pub(crate) fn stop_error(lang: Language, error: &StopError) -> String {
    match error {
        StopError::Thread => match lang {
            Language::English => "The proxy thread panicked.".to_owned(),
            Language::Korean => "프록시 스레드가 비정상 종료되었습니다.".to_owned(),
        },
    }
}

#[must_use]
pub(crate) fn https_setup_error(lang: Language, error: &HttpsSetupError) -> String {
    match error {
        HttpsSetupError::Io {
            operation,
            path,
            source,
        } => match lang {
            Language::English => format!("failed to {operation} {}: {source}", path.display()),
            Language::Korean => format!("{} 작업({operation}) 실패: {source}", path.display()),
        },
        HttpsSetupError::UnsafeDirectory(path) => match lang {
            Language::English => format!(
                "CA directory is not a private regular directory: {}",
                path.display()
            ),
            Language::Korean => format!(
                "CA 폴더가 안전한 개인 일반 디렉터리가 아닙니다: {}",
                path.display()
            ),
        },
        HttpsSetupError::UnsafeIdentity(path) => match lang {
            Language::English => format!(
                "CA identity is not a private regular file: {}",
                path.display()
            ),
            Language::Korean => format!(
                "CA 키 파일이 안전한 개인 일반 파일이 아닙니다: {}",
                path.display()
            ),
        },
        HttpsSetupError::IncompleteIdentity(path) => match lang {
            Language::English => format!(
                "CA identity is incomplete; both files must exist: {}",
                path.display()
            ),
            Language::Korean => format!(
                "CA 파일이 불완전합니다. 인증서와 키 파일이 모두 있어야 합니다: {}",
                path.display()
            ),
        },
        HttpsSetupError::MissingCertificate(path) => match lang {
            Language::English => format!("CA certificate does not exist: {}", path.display()),
            Language::Korean => format!("CA 인증서가 없습니다: {}", path.display()),
        },
        HttpsSetupError::InvalidIdentity(detail) => match lang {
            Language::English => format!("CA identity is invalid: {detail}"),
            Language::Korean => format!("CA 인증서/키가 올바르지 않습니다: {detail}"),
        },
        HttpsSetupError::NoUpstreamRoots => match lang {
            Language::English => "no trusted upstream root certificates were loaded".to_owned(),
            Language::Korean => {
                "신뢰할 수 있는 업스트림 루트 인증서를 불러오지 못했습니다".to_owned()
            }
        },
        HttpsSetupError::InvalidAdditionalRoot(path) => match lang {
            Language::English => format!("additional upstream root is invalid: {}", path.display()),
            Language::Korean => format!(
                "추가 업스트림 루트 인증서가 올바르지 않습니다: {}",
                path.display()
            ),
        },
    }
}

#[must_use]
pub(crate) fn ca_trust_error(lang: Language, error: &CaTrustError) -> String {
    match error {
        CaTrustError::UnsupportedPlatform => match lang {
            Language::English => "CA registration is not supported on this platform.".to_owned(),
            Language::Korean => "이 플랫폼에서는 CA 등록을 지원하지 않습니다.".to_owned(),
        },
        CaTrustError::MissingHome => match lang {
            Language::English => {
                "HOME must name an absolute directory to locate the browser trust store.".to_owned()
            }
            Language::Korean => {
                "브라우저 신뢰 저장소를 찾으려면 HOME에 절대 경로가 설정되어 있어야 합니다."
                    .to_owned()
            }
        },
        CaTrustError::Store(detail) => detail.clone(),
        CaTrustError::Io(source) => match lang {
            Language::English => format!("Failed to access the trust store: {source}"),
            Language::Korean => format!("신뢰 저장소에 접근하지 못했습니다: {source}"),
        },
        CaTrustError::CertificateChanged => match lang {
            Language::English => {
                "Public CA certificate is invalid or has changed; refresh the CA information."
                    .to_owned()
            }
            Language::Korean => {
                "공개 CA 인증서가 유효하지 않거나 변경되었습니다. CA 정보를 새로고침하세요."
                    .to_owned()
            }
        },
    }
}

#[must_use]
pub(crate) fn browser_launch_error(lang: Language, error: &BrowserLaunchError) -> String {
    match error {
        BrowserLaunchError::InvalidProxyAddress => match lang {
            Language::English => {
                "Browser inspection requires a listening loopback proxy.".to_owned()
            }
            Language::Korean => {
                "브라우저 검사를 위해서는 실행 중인 로컬 프록시가 필요합니다.".to_owned()
            }
        },
        BrowserLaunchError::MissingSnapHome => match lang {
            Language::English => "Firefox Snap requires an absolute HOME.".to_owned(),
            Language::Korean => {
                "Firefox Snap을 실행하려면 HOME에 절대 경로가 설정되어 있어야 합니다.".to_owned()
            }
        },
        BrowserLaunchError::ExitedBeforeOpen { browser, status } => match lang {
            Language::English => format!("{browser} exited before opening a window ({status})"),
            Language::Korean => format!("{browser}가 창을 열기 전에 종료되었습니다 ({status})"),
        },
        BrowserLaunchError::ExitedWithStatus { browser, status } => match lang {
            Language::English => format!("{browser} exited with {status}"),
            Language::Korean => format!("{browser}가 종료되었습니다 ({status})"),
        },
        BrowserLaunchError::CaSetup(err) => https_setup_error(lang, err),
        BrowserLaunchError::CaTrust(err) => ca_trust_error(lang, err),
        BrowserLaunchError::Io(err) => err.to_string(),
    }
}

/// Localized text for an inspection shell that did not start.
pub(crate) fn terminal_start_error(lang: Language, error: &TerminalError) -> String {
    let reason = terminal_error_reason(lang, error);
    match lang {
        Language::English => format!("The terminal did not start: {reason}"),
        Language::Korean => format!("터미널을 시작하지 못했습니다: {reason}"),
    }
}

/// Localized text for a terminal pane whose new size did not reach the
/// shell.
pub(crate) fn terminal_resize_error(lang: Language, error: &TerminalError) -> String {
    let reason = terminal_error_reason(lang, error);
    match lang {
        Language::English => format!("The terminal size did not change: {reason}"),
        Language::Korean => format!("터미널 크기를 바꾸지 못했습니다: {reason}"),
    }
}

fn terminal_error_reason(lang: Language, error: &TerminalError) -> String {
    match error {
        TerminalError::Ca(error) => https_setup_error(lang, error),
        TerminalError::Environment(error) => error.to_string(),
        TerminalError::Pty(message) => message.clone(),
        TerminalError::Io(error) => error.to_string(),
    }
}

/// Translates `LaunchPort::warning` text produced by `http-inspector-core`.
#[must_use]
pub(crate) fn localize_port_launch_warning(lang: Language, warning: &str) -> String {
    match lang {
        Language::English => warning.to_owned(),
        Language::Korean => {
            const ENV_SEPARATOR: &str = " HTTP_INSPECTOR_PORT ignored: ";
            if let Some((arg_part, env_rest)) = warning.split_once(ENV_SEPARATOR) {
                let first = localize_port_warning_part_ko(arg_part);
                let second = localize_port_warning_part_ko(&format!(
                    "HTTP_INSPECTOR_PORT ignored: {env_rest}"
                ));
                return format!("{first} {second}");
            }
            localize_port_warning_part_ko(warning)
        }
    }
}

fn localize_port_warning_part_ko(part: &str) -> String {
    if part == "--port ignored: it needs a value." {
        return "--port 옵션 무시됨: 값이 필요합니다.".to_owned();
    }
    if let Some(rest) = part.strip_prefix("Unknown argument \"")
        && let Some(arg) = rest.strip_suffix("\" ignored. Use --port <number>.")
    {
        return format!("알 수 없는 인수 \"{arg}\" 무시됨. --port <번호> 형식을 사용하세요.");
    }
    if let Some(error) = part.strip_prefix("--port ignored: ") {
        return format!("--port 옵션 무시됨: {}", localize_port_error_text_ko(error));
    }
    if let Some(error) = part.strip_prefix("HTTP_INSPECTOR_PORT ignored: ") {
        return format!(
            "HTTP_INSPECTOR_PORT 무시됨: {}",
            localize_port_error_text_ko(error)
        );
    }
    part.to_owned()
}

fn localize_port_error_text_ko(raw: &str) -> String {
    let lang = Language::Korean;
    if raw == "Enter a port number, or 0 to pick a free port." {
        return port_error(lang, &PortError::Empty);
    }
    if let Some(rest) = raw.strip_prefix('"')
        && let Some(value) = rest
            .strip_suffix("\" is not a port. Enter a number from 0 to 65535 (0 picks a free port).")
    {
        return port_error(lang, &PortError::Invalid(value.to_owned()));
    }
    raw.to_owned()
}
