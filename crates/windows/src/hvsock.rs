// SPDX-License-Identifier: GPL-2.0-only
//! AF_HYPERV: a Windows socket to an AF_VSOCK port of the WSL VM, which the sound (beringia-audiod) and the control
//! connection (beringia-relay) listen on. The service id of AF_VSOCK port N is a template with Data1 = N (WSL's
//! src/windows/common/hvsocket.cpp).
use windows::core::GUID;
use windows::Win32::Networking::WinSock::{
    closesocket, connect, setsockopt, socket, WSAStartup, SOCKADDR, SOCKET, SOCKET_ERROR, WINSOCK_SOCKET_TYPE, WSADATA,
};

const AF_HYPERV: u16 = 34;
const HV_PROTOCOL_RAW: i32 = 1;
const HVSOCKET_CONNECT_TIMEOUT: i32 = 1;
const SOCK_STREAM: WINSOCK_SOCKET_TYPE = WINSOCK_SOCKET_TYPE(1);
const HV_GUID_VSOCK_TEMPLATE: u128 = 0x00000000_facb_11e6_bd58_64006a7986d3;

#[repr(C)]
struct SockaddrHv {
    family: u16,
    reserved: u16,
    vm_id: GUID,
    service_id: GUID,
}

/// Winsock, once per process.
pub fn start() -> bool {
    let mut data = WSADATA::default();
    // SAFETY: WSAStartup into data
    unsafe { WSAStartup(0x0202, &mut data) == 0 }
}

/// A GUID as `wslinfo --vm-id` prints it (braces allowed).
pub fn parse_guid(s: &str) -> Option<GUID> {
    let hex: String = s.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if hex.len() != 32 || s.trim_matches(|c| c == '{' || c == '}').len() != 36 {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
}

/// A connection to AF_VSOCK `port` of VM `vm`, or None (nothing listens there yet, or the VM is gone). Waits at most
/// `timeout_ms` for the connection.
pub fn connect_port(vm: GUID, port: u32, timeout_ms: u32) -> Option<SOCKET> {
    // SAFETY: a socket, its options and connect
    unsafe {
        let s = socket(AF_HYPERV as i32, SOCK_STREAM, HV_PROTOCOL_RAW).ok()?;
        let t = timeout_ms.to_ne_bytes();
        let _ = setsockopt(s, HV_PROTOCOL_RAW, HVSOCKET_CONNECT_TIMEOUT, Some(&t));
        let addr = SockaddrHv {
            family: AF_HYPERV,
            reserved: 0,
            vm_id: vm,
            service_id: GUID::from_u128(HV_GUID_VSOCK_TEMPLATE | ((port as u128) << 96)),
        };
        if connect(
            s,
            &addr as *const SockaddrHv as *const SOCKADDR,
            std::mem::size_of::<SockaddrHv>() as i32,
        ) == SOCKET_ERROR
        {
            let _ = closesocket(s);
            return None;
        }
        Some(s)
    }
}
