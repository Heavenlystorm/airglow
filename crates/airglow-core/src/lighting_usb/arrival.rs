//! Windows may recycle a HID path even for a different unit, particularly
//! for fan controllers with no serial number. Keep a private PnP arrival
//! stamp only for the lifetime of the selection. Never serialize it.

use super::Pair;
use windows::Win32::Devices::{
    DeviceAndDriverInstallation::{
        CM_Get_DevNode_PropertyW, CM_Get_Device_Interface_PropertyW, CM_Get_Parent,
        CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CR_SUCCESS, MAX_DEVICE_ID_LEN,
    },
    Properties::{
        DEVPKEY_Device_InstanceId, DEVPKEY_Device_LastArrivalDate, DEVPROP_TYPE_FILETIME,
        DEVPROP_TYPE_STRING, DEVPROPTYPE,
    },
};
use windows::core::PCWSTR;

type Instance = [u16; MAX_DEVICE_ID_LEN as usize];

fn matches_id(buffer: &Instance, bytes: u32, kind: DEVPROPTYPE, bus: &str, pair: Pair) -> bool {
    if kind != DEVPROP_TYPE_STRING || bytes < 4 || !bytes.is_multiple_of(2) {
        return false;
    }
    let Some(units) = buffer.get(..bytes as usize / 2) else {
        return false;
    };
    let Some((&0, text)) = units.split_last() else {
        return false;
    };
    if text.contains(&0) {
        return false;
    }
    let Ok(id) = String::from_utf16(text) else {
        return false;
    };
    let expected = format!(r"{bus}\VID_{:04X}&PID_{:04X}", pair.0, pair.1);
    id.to_ascii_uppercase()
        .strip_prefix(&expected)
        .is_some_and(|s| s.starts_with(['&', '\\']))
}

fn arrival(node: u32) -> Option<u64> {
    let mut stamp = 0u64;
    let mut kind = DEVPROPTYPE::default();
    let mut bytes = size_of_val(&stamp) as u32;
    // SAFETY: CM only writes into this aligned, eight-byte output and the
    // stack-local type and length values. No pointers survive the call.
    let result = unsafe {
        CM_Get_DevNode_PropertyW(
            node,
            &DEVPKEY_Device_LastArrivalDate,
            &mut kind,
            Some((&raw mut stamp).cast()),
            &mut bytes,
            0,
        )
    };
    (result == CR_SUCCESS && kind == DEVPROP_TYPE_FILETIME && bytes == 8 && stamp != 0)
        .then_some(stamp)
}

pub(super) fn for_interface(path: &str, pair: Pair) -> Option<u64> {
    if path.is_empty() || path.contains('\0') {
        return None;
    }
    let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut instance: Instance = [0; MAX_DEVICE_ID_LEN as usize];
    let mut bytes = size_of_val(&instance) as u32;
    let mut kind = DEVPROPTYPE::default();
    let mut node = 0;
    // SAFETY: live NUL-terminated UTF-16 input and sized output buffer.
    // The returned instance ID must itself be a complete UTF-16 string
    // with an exact vendor/product match before we use it as an input.
    unsafe {
        if CM_Get_Device_Interface_PropertyW(
            PCWSTR(path.as_ptr()),
            &DEVPKEY_Device_InstanceId,
            &mut kind,
            Some(instance.as_mut_ptr().cast()),
            &mut bytes,
            0,
        ) != CR_SUCCESS
            || !matches_id(&instance, bytes, kind, "HID", pair)
            || CM_Locate_DevNodeW(
                &mut node,
                PCWSTR(instance.as_ptr()),
                CM_LOCATE_DEVNODE_NORMAL,
            ) != CR_SUCCESS
        {
            return None;
        }
    }
    if let Some(value) = arrival(node) {
        return Some(value);
    }
    // Some stacks expose the timestamp only on the owning USB function.
    // Never use the arrival date of the hub or a different device.
    let mut parent = 0;
    bytes = size_of_val(&instance) as u32;
    // SAFETY: as above. Only an immediate parent with a checked ID qualifies.
    unsafe {
        if CM_Get_Parent(&mut parent, node, 0) != CR_SUCCESS
            || CM_Get_DevNode_PropertyW(
                parent,
                &DEVPKEY_Device_InstanceId,
                &mut kind,
                Some(instance.as_mut_ptr().cast()),
                &mut bytes,
                0,
            ) != CR_SUCCESS
            || !matches_id(&instance, bytes, kind, "USB", pair)
        {
            return None;
        }
    }
    arrival(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_matching_instance_can_anchor_a_selection() {
        let pair = (0x264a, 0x232e);
        let mut buf = [0; MAX_DEVICE_ID_LEN as usize];
        let id = r"hid\vid_264a&pid_232E&mi_00\opaque";
        let n = id.encode_utf16().count();
        for (out, ch) in buf.iter_mut().zip(id.encode_utf16()) {
            *out = ch;
        }
        let bytes = (n + 1) as u32 * 2;
        assert!(matches_id(&buf, bytes, DEVPROP_TYPE_STRING, "HID", pair));
        assert!(!matches_id(&buf, bytes, DEVPROP_TYPE_STRING, "USB", pair));
        assert!(!matches_id(
            &buf,
            bytes,
            DEVPROP_TYPE_STRING,
            "HID",
            (0x264a, 0x232d)
        ));
        assert!(!matches_id(&buf, bytes, DEVPROP_TYPE_FILETIME, "HID", pair));
        for truncated in [0, 1, bytes - 2, bytes - 1, bytes + 2, 500] {
            assert!(!matches_id(
                &buf,
                truncated,
                DEVPROP_TYPE_STRING,
                "HID",
                pair
            ));
        }
        buf[r"HID\VID_264A&PID_232E".len()] = 48;
        assert!(!matches_id(&buf, bytes, DEVPROP_TYPE_STRING, "HID", pair));
    }
}
