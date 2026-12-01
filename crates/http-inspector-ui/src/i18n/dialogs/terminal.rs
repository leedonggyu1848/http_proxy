//! Inspection terminal pane UI text catalog.

define_catalog! {
    pub(crate) struct TerminalText {
        terminal,
        restart,
        proxy_stopped,
        proxy_changed,
    }
    tooltips: pub(crate) struct TerminalTooltips {
        shows_shell,
        start_proxy_first,
        restart,
    }
    en = {
        terminal: "Terminal",
        restart: "Restart",
        proxy_stopped: "Proxy stopped",
        proxy_changed: "Proxy changed",
    }
    en_tooltips = {
        shows_shell: "Shows a shell whose programs send HTTP and HTTPS through this proxy.",
        start_proxy_first: "Start the proxy to open an inspection terminal.",
        restart: "Starts a new shell for the current proxy.",
    }
    ko = {
        terminal: "터미널",
        restart: "다시 시작",
        proxy_stopped: "프록시 중지됨",
        proxy_changed: "프록시 변경됨",
    }
    ko_tooltips = {
        shows_shell: "실행한 프로그램의 HTTP와 HTTPS가 이 프록시를 거치는 셸을 보여 줍니다.",
        start_proxy_first: "검사 터미널을 열려면 프록시를 시작하세요.",
        restart: "현재 프록시로 새 셸을 시작합니다.",
    }
}
