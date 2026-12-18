# `forward.rs`에서 HTTP 헤더와 본문 전달 따라가기

[개발자 가이드](../README.md) · [`forward.rs` 열기](../../../crates/http-inspector-core/src/interception/forward.rs)

이 파일에서 가장 중요한 시점은 업스트림이 응답 헤더를 보낸 순간이다. 프록시는 이때 상태 코드와 헤더를 캡처한 뒤, 본문이 계속 도착하는 동안 클라이언트로 전달한다. 평문 HTTP와 복호화된 HTTPS가 이 전달 경로를 공유한다.

## 1. `forward_http`가 평문 목적지를 준비한다

`upstream_target`이 요청 대상에서 호스트와 포트에 해당하는 `authority`와 서버에 보낼 `path`를 구한다. 파싱이나 검증에 실패하면 `FailureStage::Request`와 400을 반환한다. `forward_http`는 목적지의 호스트와 포트로 풀 키를 만들고 `forward_pooled`를 호출한다. [평문 HTTP 진입점](../../../crates/http-inspector-core/src/interception/forward.rs) · [복호화된 HTTPS 진입점](../../../crates/http-inspector-core/src/interception/inspect.rs)

## 2. `forward_pooled`가 연결을 고르고 요청을 보낸다

`acquire_connection`은 같은 목적지에 재사용할 수 있는 연결이 있는지 확인한다. WebSocket 핸드셰이크에는 항상 새 연결을 쓴다. 새 연결이 필요하면 평문 HTTP는 `dial_plain`으로 연결하고, 복호화된 HTTPS는 TLS 협상 결과에 따라 HTTP/1.1 또는 HTTP/2를 쓴다. `UpstreamTarget::prepare_head`가 협상한 프로토콜에 맞게 URI와 헤더를 바꾸면 전송 시간 측정을 시작한다. `send_once`가 Hyper를 통해 요청을 보낸다.

`observe_request`는 본문을 `ObservedBody`로 감싼다. Hyper가 프레임을 읽을 때마다 해당 바이트를 기록하고 원래 프레임을 전달한다. [본문 관찰](../../../crates/http-inspector-core/src/interception/capture.rs)

재사용한 연결에서 멱등 요청을 보낼 때는 원래 요청 헤더와 본문을 다시 읽을 핸들을 함께 보관한다. 응답을 받기 전에 이 연결이 끊기면 새 연결로 한 번만 재시도한다. 이미 읽은 바이트는 버퍼에서 내보내고 나머지는 원래 본문에서 계속 읽으므로 같은 바이트를 두 번 기록하지 않는다. 이미 읽은 양이 `MAX_RETRY_BODY_BYTES`를 넘거나 트레일러를 읽었으면 재시도하지 않는다. [재시도 조건](../../../crates/http-inspector-core/src/interception/pool/policy.rs) · [본문 버퍼](../../../crates/http-inspector-core/src/interception/pool/replay.rs)

## 3. 응답 헤더가 결과를 확정한다

| 분기 | 코드에서 하는 일 |
| --- | --- |
| Hyper HTTP 초기화 실패 | `FailureStage::Connect`로 기록하고 502를 만든다. |
| `send_request`에서 제한 시간 내 응답 헤더를 얻지 못함 | `FailureStage::ResponseTimeout`으로 기록하고 504를 만든다. 제한 시간은 응답 헤더를 얻을 때까지 적용된다. |
| 재시도할 수 없거나 재시도에서도 HTTP 오류 반환 | `FailureStage::Response`로 기록하고 502를 만든다. |
| 응답 헤더 수신 | 헤더를 캡처하고 `Outcome::Response`를 확정한다. 전달용 응답에서 연결 단위 헤더를 제거한 뒤 본문을 `ObservedBody`로 감싸 반환한다. |

응답의 헤더 캡처가 전달용 헤더 정리보다 앞선다는 점에 유의한다. 산출물도 구분한다. 502와 504를 프록시가 만들어 보낸 분기는 레코드에 `Outcome::Failed`를 남긴다. 업스트림이 실제로 보낸 5xx 헤더는 `Outcome::Response`로 기록된다. 두 경로는 Requests 화면에서 서로 다른 결과로 분류된다. [응답 분기](../../../crates/http-inspector-core/src/interception/forward.rs) · [실패 응답 생성](../../../crates/http-inspector-core/src/interception.rs)

헤더를 받은 뒤 본문이 중간에 끊기면 이미 확정된 상태 코드는 유지되고 본문의 수명 상태가 바뀐다. 이 상태의 소유권과 시간 계산은 [`record.rs` 해설](exchange-record.md)에 있다.

## 동작을 확인하는 테스트

```bash
cargo test --test proxy_behavior strips_fields_named_by_connection_in_both_directions
cargo test --test proxy_behavior records_a_timeout_when_upstream_never_responds
cargo test -p http-inspector-core --test upstream_pool
cargo test -p http-inspector-core --test body_completion relays_each_chunk_before_the_body_ends
```

마지막 테스트는 서버가 전체 본문을 보내기 전에 첫 청크를 클라이언트에서 읽어 전달이 스트리밍되는지 확인한다. [헤더 정리 테스트](../../../tests/proxy_behavior.rs) · [헤더 대기 테스트](../../../tests/proxy_behavior.rs) · [본문 전달 테스트](../../../crates/http-inspector-core/tests/body_completion.rs)
