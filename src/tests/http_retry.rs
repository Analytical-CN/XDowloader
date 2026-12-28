//! HTTP 层瞬时错误重试回归：模拟服务端「收到请求后未响应即断开」（Android 上表现为
//! EAGAIN "Try again (os error 11)" / UnexpectedEof），验证客户端会换新连接重试并成功。
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use xd_core::net::{CookieJar, Http, Request};

fn spawn_flaky_server(ok_on_attempt: usize, expect_accepts: usize) -> (u16, Arc<AtomicUsize>, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let count = Arc::new(AtomicUsize::new(0));
    let c2 = count.clone();
    let h = thread::spawn(move || {
        for i in 0..expect_accepts {
            let (mut s, _) = match listener.accept() {
                Ok(x) => x,
                Err(_) => break,
            };
            c2.fetch_add(1, Ordering::SeqCst);
            let _ = s.set_read_timeout(Some(Duration::from_millis(800)));
            let mut buf = [0u8; 1024];
            let _ = s.read(&mut buf);
            if i + 1 == ok_on_attempt {
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                let _ = s.flush();
            }
            // 其它尝试：直接关闭连接（不发任何响应字节）→ 客户端读到 EOF / 连接重置
        }
    });
    (port, count, h)
}

fn client() -> Http {
    Http::new(Arc::new(CookieJar::new()))
}

#[test]
fn retries_after_connection_closed_then_succeeds() {
    let (port, count, h) = spawn_flaky_server(2, 2);
    let req = Request::get(format!("http://127.0.0.1:{}/flaky", port))
        .timeout_ms(1500)
        .retries(2);
    let resp = client().send(req).expect("第二次连接应成功");
    assert_eq!(resp.status, 200);
    assert_eq!(resp.text(), "ok");
    h.join().unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[test]
fn exhausted_retries_returns_error_after_all_attempts() {
    let (port, count, h) = spawn_flaky_server(99, 3);
    let req = Request::get(format!("http://127.0.0.1:{}/always-bad", port))
        .timeout_ms(1500)
        .retries(2);
    let err = client().send(req).expect_err("三次都失败应返回错误");
    assert!(err.status.is_none());
    h.join().unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 3, "默认 retries=2 即最多 3 次尝试");
}

#[test]
fn retries_can_be_disabled() {
    let (port, count, h) = spawn_flaky_server(99, 1);
    let req = Request::get(format!("http://127.0.0.1:{}/no-retry", port))
        .timeout_ms(1500)
        .retries(0);
    assert!(client().send(req).is_err());
    h.join().unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 1);
}
