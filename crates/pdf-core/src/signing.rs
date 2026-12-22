use crate::fonts;
use crate::pdfium_ffi::{
    to_utf16_null, with_pdfium, FsMatrix, FsRectF, OwnedDoc, OwnedPage, PdfiumApi,
    FPDF_BITMAP_BGRA, FPDF_FILLMODE_WINDING, FPDF_FONT_TRUETYPE, FPDF_FORMFIELD_SIGNATURE,
};
use crate::types::{
    NormRect, PdfError, PdfResult, PdfSignatureStatus, SignCertSource, SignPdfReq, SigningCertInfo,
};
use lopdf::{Dictionary, Document, Object, ObjectId, StringFormat};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};

const SIG_CONTENTS_BYTES: usize = 8192;
const BYTE_RANGE_PLACEHOLDER: &str = "[0 1000000000 1000000000 1000000000]";

#[cfg(windows)]
mod win_crypto {
    use super::*;

    const X509_ASN_ENCODING: u32 = 0x0000_0001;
    const PKCS_7_ASN_ENCODING: u32 = 0x0001_0000;
    const ENCODING: u32 = X509_ASN_ENCODING | PKCS_7_ASN_ENCODING;

    const CERT_NAME_SIMPLE_DISPLAY_TYPE: u32 = 4;
    const CERT_NAME_ISSUER_FLAG: u32 = 0x1;
    const CERT_SHA1_HASH_PROP_ID: u32 = 3;
    const CERT_X500_NAME_STR: u32 = 3;

    const CRYPT_ACQUIRE_SILENT_FLAG: u32 = 0x0000_0040;
    const CRYPT_ACQUIRE_ALLOW_NCRYPT_KEY_FLAG: u32 = 0x0001_0000;
    const CERT_NCRYPT_KEY_SPEC: u32 = 0xFFFF_FFFF;

    const PKCS12_NO_PERSIST_KEY: u32 = 0x0000_8000;
    const PROV_RSA_AES: u32 = 24;
    const AT_SIGNATURE: u32 = 2;
    const CRYPT_DELETEKEYSET: u32 = 0x0000_0010;
    const CRYPT_VERIFYCONTEXT: u32 = 0xF000_0000;
    const CALG_SHA1: u32 = 0x0000_8004;
    const CALG_SHA_256: u32 = 0x0000_800C;
    const CERT_STORE_PROV_MSG: usize = 1;
    const CERT_STORE_PROV_PKCS7: usize = 5;
    const CMSG_SIGNER_CERT_INFO_PARAM: u32 = 7;
    const CERT_CHAIN_CACHE_END_CERT: u32 = 0x0000_0001;
    const CERT_CHAIN_POLICY_BASE: usize = 1;

    const OID_SHA256: &[u8] = b"2.16.840.1.101.3.4.2.1\0";
    const OID_RSA_SHA256: &[u8] = b"1.2.840.113549.1.1.11\0";

    #[derive(Debug, Clone, Default)]
    pub struct CertMetadata {
        pub signer_cn: String,
        pub issuer_cn: String,
        pub valid_from: String,
        pub valid_to: String,
        pub chain_trusted: bool,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct FileTime {
        pub dw_low_date_time: u32,
        pub dw_high_date_time: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct SystemTime {
        pub w_year: u16,
        pub w_month: u16,
        pub w_day_of_week: u16,
        pub w_day: u16,
        pub w_hour: u16,
        pub w_minute: u16,
        pub w_second: u16,
        pub w_milliseconds: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CryptoApiBlob {
        pub cb_data: u32,
        pub pb_data: *mut u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CryptBitBlob {
        pub cb_data: u32,
        pub pb_data: *mut u8,
        pub c_unused_bits: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct CryptAlgorithmIdentifier {
        pub psz_obj_id: *const c_char,
        pub parameters: CryptoApiBlob,
    }

    #[repr(C)]
    pub struct CertPublicKeyInfo {
        pub algorithm: CryptAlgorithmIdentifier,
        pub public_key: CryptBitBlob,
    }

    #[repr(C)]
    pub struct CertInfo {
        pub dw_version: u32,
        pub serial_number: CryptoApiBlob,
        pub signature_algorithm: CryptAlgorithmIdentifier,
        pub issuer: CryptoApiBlob,
        pub not_before: FileTime,
        pub not_after: FileTime,
        pub subject: CryptoApiBlob,
        pub subject_public_key_info: CertPublicKeyInfo,
        pub issuer_unique_id: CryptBitBlob,
        pub subject_unique_id: CryptBitBlob,
        pub c_extension: u32,
        pub rg_extension: *mut c_void,
    }

    #[repr(C)]
    pub struct CertContext {
        pub dw_cert_encoding_type: u32,
        pub pb_cert_encoded: *mut u8,
        pub cb_cert_encoded: u32,
        pub p_cert_info: *mut CertInfo,
        pub h_cert_store: *mut c_void,
    }

    #[repr(C)]
    struct CryptKeyProvInfo {
        pwsz_container_name: *mut u16,
        pwsz_prov_name: *mut u16,
        dw_prov_type: u32,
        dw_flags: u32,
        c_prov_param: u32,
        rg_prov_param: *mut c_void,
        dw_key_spec: u32,
    }

    #[repr(C)]
    struct CryptSignMessagePara {
        cb_size: u32,
        dw_msg_encoding_type: u32,
        p_signing_cert: *const CertContext,
        hash_algorithm: CryptAlgorithmIdentifier,
        pv_hash_aux_info: *mut c_void,
        c_msg_cert: u32,
        rgp_msg_cert: *const *const CertContext,
        c_msg_crl: u32,
        rgp_msg_crl: *const *const c_void,
        c_auth_attr: u32,
        rg_auth_attr: *const c_void,
        c_unauth_attr: u32,
        rg_unauth_attr: *const c_void,
        dw_flags: u32,
        dw_inner_content_type: u32,
    }

    #[repr(C)]
    struct CryptVerifyMessagePara {
        cb_size: u32,
        dw_msg_and_cert_encoding_type: u32,
        h_crypt_prov: usize,
        pfn_get_signer_certificate: *const c_void,
        pv_get_arg: *mut c_void,
    }

    #[repr(C)]
    struct CtlUsage {
        c_usage_identifier: u32,
        rgpsz_usage_identifier: *mut *const c_char,
    }

    #[repr(C)]
    struct CertUsageMatch {
        dw_type: u32,
        usage: CtlUsage,
    }

    #[repr(C)]
    struct CertChainPara {
        cb_size: u32,
        requested_usage: CertUsageMatch,
    }

    #[repr(C)]
    struct CertChainPolicyPara {
        cb_size: u32,
        dw_flags: u32,
        pv_extra_policy_para: *mut c_void,
    }

    #[repr(C)]
    struct CertChainPolicyStatus {
        cb_size: u32,
        dw_error: u32,
        l_chain_index: i32,
        l_element_index: i32,
        pv_extra_policy_status: *mut c_void,
    }

    #[link(name = "crypt32")]
    extern "system" {
        fn CertOpenSystemStoreW(h_prov: usize, sz_subsystem_protocol: *const u16) -> *mut c_void;
        fn CertOpenStore(
            lpsz_store_provider: usize,
            dw_encoding_type: u32,
            h_crypt_prov: usize,
            dw_flags: u32,
            pv_para: *const c_void,
        ) -> *mut c_void;
        fn CertCloseStore(h_cert_store: *mut c_void, dw_flags: u32) -> c_int;
        fn CertEnumCertificatesInStore(
            h_cert_store: *mut c_void,
            p_prev_cert_context: *const CertContext,
        ) -> *const CertContext;
        fn CertGetSubjectCertificateFromStore(
            h_cert_store: *mut c_void,
            dw_cert_encoding_type: u32,
            p_cert_id: *const c_void,
        ) -> *const CertContext;
        fn CertCreateCertificateContext(
            dw_cert_encoding_type: u32,
            pb_cert_encoded: *const u8,
            cb_cert_encoded: u32,
        ) -> *const CertContext;
        fn CertDuplicateCertificateContext(p_cert_context: *const CertContext) -> *const CertContext;
        fn CertFreeCertificateContext(p_cert_context: *const CertContext) -> c_int;
        fn CertGetNameStringW(
            p_cert_context: *const CertContext,
            dw_type: u32,
            dw_flags: u32,
            pv_type_para: *mut c_void,
            psz_name_string: *mut u16,
            cch_name_string: u32,
        ) -> u32;
        fn CertGetCertificateContextProperty(
            p_cert_context: *const CertContext,
            dw_prop_id: u32,
            pv_data: *mut c_void,
            pcb_data: *mut u32,
        ) -> c_int;
        fn CertGetCertificateChain(
            h_chain_engine: *mut c_void,
            p_cert_context: *const CertContext,
            p_time: *const FileTime,
            h_additional_store: *mut c_void,
            p_chain_para: *const CertChainPara,
            dw_flags: u32,
            pv_reserved: *mut c_void,
            pp_chain_context: *mut *const c_void,
        ) -> c_int;
        fn CertFreeCertificateChain(p_chain_context: *const c_void);
        fn CertVerifyCertificateChainPolicy(
            psz_policy_oid: usize,
            p_chain_context: *const c_void,
            p_policy_para: *const CertChainPolicyPara,
            p_policy_status: *mut CertChainPolicyStatus,
        ) -> c_int;
        fn CryptImportPublicKeyInfo(
            h_crypt_prov: usize,
            dw_cert_encoding_type: u32,
            p_info: *const CertPublicKeyInfo,
            ph_key: *mut usize,
        ) -> c_int;
        fn CryptMsgOpenToDecode(
            dw_msg_encoding_type: u32,
            dw_flags: u32,
            dw_msg_type: u32,
            h_crypt_prov: usize,
            p_recipient_info: *const c_void,
            p_stream_info: *const c_void,
        ) -> *mut c_void;
        fn CryptMsgUpdate(
            h_crypt_msg: *mut c_void,
            pb_data: *const u8,
            cb_data: u32,
            f_final: c_int,
        ) -> c_int;
        fn CryptMsgGetParam(
            h_crypt_msg: *mut c_void,
            dw_param_type: u32,
            dw_index: u32,
            pv_data: *mut c_void,
            pcb_data: *mut u32,
        ) -> c_int;
        fn CryptMsgClose(h_crypt_msg: *mut c_void) -> c_int;
        fn CryptAcquireCertificatePrivateKey(
            p_cert: *const CertContext,
            dw_flags: u32,
            pv_parameters: *mut c_void,
            ph_crypt_prov_or_ncrypt_key: *mut usize,
            pdw_key_spec: *mut u32,
            pf_caller_free_prov_or_ncrypt_key: *mut c_int,
        ) -> c_int;
        fn PFXImportCertStore(
            p_pfx: *const CryptoApiBlob,
            sz_password: *const u16,
            dw_flags: u32,
        ) -> *mut c_void;
        fn CertStrToNameW(
            dw_cert_encoding_type: u32,
            psz_x500: *const u16,
            dw_str_type: u32,
            pv_reserved: *mut c_void,
            pb_encoded: *mut u8,
            pcb_encoded: *mut u32,
            ppsz_error: *mut *const u16,
        ) -> c_int;
        fn CertCreateSelfSignCertificate(
            h_crypt_prov_or_ncrypt_key: usize,
            p_subject_issuer_blob: *const CryptoApiBlob,
            dw_flags: u32,
            p_key_prov_info: *const CryptKeyProvInfo,
            p_signature_algorithm: *const CryptAlgorithmIdentifier,
            p_start_time: *const SystemTime,
            p_end_time: *const SystemTime,
            p_extensions: *const c_void,
        ) -> *const CertContext;
        fn CryptSignMessage(
            p_sign_para: *const CryptSignMessagePara,
            f_detached_signature: c_int,
            c_to_be_signed: u32,
            rgpb_to_be_signed: *const *const u8,
            rgcb_to_be_signed: *const u32,
            pb_signed_blob: *mut u8,
            pcb_signed_blob: *mut u32,
        ) -> c_int;
        fn CryptVerifyMessageSignature(
            p_verify_para: *const CryptVerifyMessagePara,
            dw_signer_index: u32,
            pb_signed_blob: *const u8,
            cb_signed_blob: u32,
            pb_decoded: *mut u8,
            pcb_decoded: *mut u32,
            pp_signer_cert: *mut *const CertContext,
        ) -> c_int;
        fn CryptVerifyDetachedMessageSignature(
            p_verify_para: *const CryptVerifyMessagePara,
            dw_signer_index: u32,
            pb_detached_sign_blob: *const u8,
            cb_detached_sign_blob: u32,
            c_to_be_signed: u32,
            rgpb_to_be_signed: *const *const u8,
            rgcb_to_be_signed: *const u32,
            pp_signer_cert: *mut *const CertContext,
        ) -> c_int;
    }

    #[link(name = "advapi32")]
    extern "system" {
        fn CryptReleaseContext(h_prov: usize, dw_flags: u32) -> c_int;
        fn CryptAcquireContextW(
            ph_prov: *mut usize,
            sz_container: *const u16,
            sz_provider: *const u16,
            dw_prov_type: u32,
            dw_flags: u32,
        ) -> c_int;
        fn CryptCreateHash(
            h_prov: usize,
            algid: u32,
            h_key: usize,
            dw_flags: u32,
            ph_hash: *mut usize,
        ) -> c_int;
        fn CryptHashData(
            h_hash: usize,
            pb_data: *const u8,
            dw_data_len: u32,
            dw_flags: u32,
        ) -> c_int;
        fn CryptVerifySignatureW(
            h_hash: usize,
            pb_signature: *const u8,
            dw_sig_len: u32,
            h_pub_key: usize,
            s_description: *const u16,
            dw_flags: u32,
        ) -> c_int;
        fn CryptDestroyHash(h_hash: usize) -> c_int;
        fn CryptDestroyKey(h_key: usize) -> c_int;
    }

    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptOpenAlgorithmProvider(
            ph_algorithm: *mut *mut c_void,
            psz_alg_id: *const u16,
            psz_implementation: *const u16,
            dw_flags: u32,
        ) -> i32;
        fn BCryptCloseAlgorithmProvider(h_algorithm: *mut c_void, dw_flags: u32) -> i32;
        fn BCryptCreateHash(
            h_algorithm: *mut c_void,
            ph_hash: *mut *mut c_void,
            pb_hash_object: *mut u8,
            cb_hash_object: u32,
            pb_secret: *mut u8,
            cb_secret: u32,
            dw_flags: u32,
        ) -> i32;
        fn BCryptHashData(
            h_hash: *mut c_void,
            pb_input: *const u8,
            cb_input: u32,
            dw_flags: u32,
        ) -> i32;
        fn BCryptFinishHash(
            h_hash: *mut c_void,
            pb_output: *mut u8,
            cb_output: u32,
            dw_flags: u32,
        ) -> i32;
        fn BCryptDestroyHash(h_hash: *mut c_void) -> i32;
    }

    #[link(name = "ncrypt")]
    extern "system" {
        fn NCryptFreeObject(h_object: usize) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn FileTimeToSystemTime(lp_file_time: *const FileTime, lp_system_time: *mut SystemTime) -> c_int;
        fn GetSystemTime(lp_system_time: *mut SystemTime);
        fn GetLastError() -> u32;
    }

    pub fn current_utc_system_time() -> SystemTime {
        let mut st = SystemTime::default();
        unsafe { GetSystemTime(&mut st) };
        st
    }

    fn cert_name_string(cert: *const CertContext, flags: u32) -> String {
        let len = unsafe {
            CertGetNameStringW(
                cert,
                CERT_NAME_SIMPLE_DISPLAY_TYPE,
                flags,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        if len <= 1 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize];
        unsafe {
            CertGetNameStringW(
                cert,
                CERT_NAME_SIMPLE_DISPLAY_TYPE,
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                len,
            );
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..end])
    }

    fn cert_thumbprint_hex(cert: *const CertContext) -> String {
        let mut hash = [0u8; 20];
        let mut cb = hash.len() as u32;
        let ok = unsafe {
            CertGetCertificateContextProperty(
                cert,
                CERT_SHA1_HASH_PROP_ID,
                hash.as_mut_ptr() as *mut c_void,
                &mut cb,
            )
        };
        if ok == 0 {
            return String::new();
        }
        let mut s = String::with_capacity((cb as usize) * 2);
        for &b in &hash[..cb as usize] {
            s.push_str(&format!("{:02X}", b));
        }
        s
    }

    fn cert_has_private_key(cert: *const CertContext) -> bool {
        let mut handle: usize = 0;
        let mut key_spec: u32 = 0;
        let mut caller_free: c_int = 0;
        let ok = unsafe {
            CryptAcquireCertificatePrivateKey(
                cert,
                CRYPT_ACQUIRE_SILENT_FLAG | CRYPT_ACQUIRE_ALLOW_NCRYPT_KEY_FLAG,
                std::ptr::null_mut(),
                &mut handle,
                &mut key_spec,
                &mut caller_free,
            )
        };
        if ok != 0 && caller_free != 0 && handle != 0 {
            unsafe {
                if key_spec == CERT_NCRYPT_KEY_SPEC {
                    let _ = NCryptFreeObject(handle);
                } else {
                    let _ = CryptReleaseContext(handle, 0);
                }
            }
        }
        ok != 0
    }

    fn cert_not_before_iso(cert: *const CertContext) -> String {
        unsafe {
            if cert.is_null() || (*cert).p_cert_info.is_null() {
                return String::new();
            }
            let ft = (*(*cert).p_cert_info).not_before;
            let mut st = SystemTime::default();
            if FileTimeToSystemTime(&ft, &mut st) != 0 {
                format!("{:04}-{:02}-{:02}", st.w_year, st.w_month, st.w_day)
            } else {
                String::new()
            }
        }
    }

    fn cert_valid_until_iso(cert: *const CertContext) -> String {
        unsafe {
            if cert.is_null() || (*cert).p_cert_info.is_null() {
                return String::new();
            }
            let ft = (*(*cert).p_cert_info).not_after;
            let mut st = SystemTime::default();
            if FileTimeToSystemTime(&ft, &mut st) != 0 {
                format!("{:04}-{:02}-{:02}", st.w_year, st.w_month, st.w_day)
            } else {
                String::new()
            }
        }
    }

    fn evaluate_cert_chain_trusted(cert: *const CertContext, extra_store: *mut c_void) -> bool {
        if cert.is_null() {
            return false;
        }
        let chain_para = CertChainPara {
            cb_size: std::mem::size_of::<CertChainPara>() as u32,
            requested_usage: CertUsageMatch {
                dw_type: 0,
                usage: CtlUsage {
                    c_usage_identifier: 0,
                    rgpsz_usage_identifier: std::ptr::null_mut(),
                },
            },
        };
        let mut chain_ctx: *const c_void = std::ptr::null();
        let ok = unsafe {
            CertGetCertificateChain(
                std::ptr::null_mut(),
                cert,
                std::ptr::null(),
                extra_store,
                &chain_para,
                CERT_CHAIN_CACHE_END_CERT,
                std::ptr::null_mut(),
                &mut chain_ctx,
            )
        };
        if ok == 0 || chain_ctx.is_null() {
            return false;
        }
        let policy_para = CertChainPolicyPara {
            cb_size: std::mem::size_of::<CertChainPolicyPara>() as u32,
            dw_flags: 0,
            pv_extra_policy_para: std::ptr::null_mut(),
        };
        let mut policy_status = CertChainPolicyStatus {
            cb_size: std::mem::size_of::<CertChainPolicyStatus>() as u32,
            dw_error: 0xFFFF_FFFF,
            l_chain_index: -1,
            l_element_index: -1,
            pv_extra_policy_status: std::ptr::null_mut(),
        };
        let verified = unsafe {
            CertVerifyCertificateChainPolicy(
                CERT_CHAIN_POLICY_BASE,
                chain_ctx,
                &policy_para,
                &mut policy_status,
            )
        };
        unsafe { CertFreeCertificateChain(chain_ctx) };
        verified != 0 && policy_status.dw_error == 0
    }

    fn extract_cert_metadata(cert: *const CertContext, extra_store: *mut c_void) -> CertMetadata {
        CertMetadata {
            signer_cn: cert_name_string(cert, 0),
            issuer_cn: cert_name_string(cert, CERT_NAME_ISSUER_FLAG),
            valid_from: cert_not_before_iso(cert),
            valid_to: cert_valid_until_iso(cert),
            chain_trusted: evaluate_cert_chain_trusted(cert, extra_store),
        }
    }

    pub fn compute_hash(alg_name: &str, parts: &[&[u8]]) -> Option<Vec<u8>> {
        let out_len = match alg_name {
            "SHA1" => 20usize,
            "SHA256" => 32usize,
            "SHA384" => 48usize,
            "SHA512" => 64usize,
            _ => return None,
        };
        let w_alg = to_utf16_null(alg_name);
        let mut h_alg: *mut c_void = std::ptr::null_mut();
        if unsafe {
            BCryptOpenAlgorithmProvider(&mut h_alg, w_alg.as_ptr(), std::ptr::null(), 0)
        } != 0
            || h_alg.is_null()
        {
            return None;
        }
        let mut h_hash: *mut c_void = std::ptr::null_mut();
        let rc_create = unsafe {
            BCryptCreateHash(
                h_alg,
                &mut h_hash,
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                0,
                0,
            )
        };
        if rc_create != 0 || h_hash.is_null() {
            unsafe { BCryptCloseAlgorithmProvider(h_alg, 0) };
            return None;
        }
        let mut ok = true;
        for part in parts {
            if !part.is_empty()
                && unsafe { BCryptHashData(h_hash, part.as_ptr(), part.len() as u32, 0) } != 0
            {
                ok = false;
                break;
            }
        }
        let mut digest = vec![0u8; out_len];
        if ok
            && unsafe { BCryptFinishHash(h_hash, digest.as_mut_ptr(), digest.len() as u32, 0) } != 0
        {
            ok = false;
        }
        unsafe {
            BCryptDestroyHash(h_hash);
            BCryptCloseAlgorithmProvider(h_alg, 0);
        }
        if ok {
            Some(digest)
        } else {
            None
        }
    }

    pub fn inspect_cms_signer_cert(der: &[u8]) -> Option<CertMetadata> {
        if der.is_empty() {
            return None;
        }
        unsafe {
            let hmsg = CryptMsgOpenToDecode(
                ENCODING,
                0,
                0,
                0,
                std::ptr::null(),
                std::ptr::null(),
            );
            if !hmsg.is_null() {
                if CryptMsgUpdate(hmsg, der.as_ptr(), der.len() as u32, 1) != 0 {
                    let store = CertOpenStore(
                        CERT_STORE_PROV_MSG,
                        ENCODING,
                        0,
                        0,
                        hmsg as *const c_void,
                    );
                    if !store.is_null() {
                        let mut cb: u32 = 0;
                        let mut result = None;
                        if CryptMsgGetParam(
                            hmsg,
                            CMSG_SIGNER_CERT_INFO_PARAM,
                            0,
                            std::ptr::null_mut(),
                            &mut cb,
                        ) != 0
                            && cb > 0
                        {
                            let mut ci_buf = vec![0u8; cb as usize];
                            if CryptMsgGetParam(
                                hmsg,
                                CMSG_SIGNER_CERT_INFO_PARAM,
                                0,
                                ci_buf.as_mut_ptr() as *mut c_void,
                                &mut cb,
                            ) != 0
                            {
                                let signer = CertGetSubjectCertificateFromStore(
                                    store,
                                    ENCODING,
                                    ci_buf.as_ptr() as *const c_void,
                                );
                                if !signer.is_null() {
                                    result = Some(extract_cert_metadata(signer, store));
                                    CertFreeCertificateContext(signer);
                                }
                            }
                        }
                        if result.is_none() {
                            // Fallback: pick first leaf cert (subject != issuer) in store
                            let mut prev: *const CertContext = std::ptr::null();
                            let mut fallback_any: Option<CertMetadata> = None;
                            loop {
                                let ctx = CertEnumCertificatesInStore(store, prev);
                                if ctx.is_null() {
                                    break;
                                }
                                prev = ctx;
                                let meta = extract_cert_metadata(ctx, store);
                                if meta.signer_cn != meta.issuer_cn && !meta.signer_cn.is_empty() {
                                    result = Some(meta);
                                    CertFreeCertificateContext(ctx);
                                    break;
                                }
                                if fallback_any.is_none() {
                                    fallback_any = Some(meta);
                                }
                            }
                            if result.is_none() {
                                result = fallback_any;
                            }
                        }
                        CertCloseStore(store, 0);
                        CryptMsgClose(hmsg);
                        if result.is_some() {
                            return result;
                        }
                    } else {
                        CryptMsgClose(hmsg);
                    }
                } else {
                    CryptMsgClose(hmsg);
                }
            }

            // Secondary fallback via CERT_STORE_PROV_PKCS7
            let blob = CryptoApiBlob {
                cb_data: der.len() as u32,
                pb_data: der.as_ptr() as *mut u8,
            };
            let store = CertOpenStore(
                CERT_STORE_PROV_PKCS7,
                ENCODING,
                0,
                0,
                &blob as *const CryptoApiBlob as *const c_void,
            );
            if store.is_null() {
                return None;
            }
            let mut prev: *const CertContext = std::ptr::null();
            let mut chosen: Option<CertMetadata> = None;
            loop {
                let ctx = CertEnumCertificatesInStore(store, prev);
                if ctx.is_null() {
                    break;
                }
                prev = ctx;
                let meta = extract_cert_metadata(ctx, store);
                if meta.signer_cn != meta.issuer_cn && !meta.signer_cn.is_empty() {
                    chosen = Some(meta);
                    CertFreeCertificateContext(ctx);
                    break;
                }
                if chosen.is_none() {
                    chosen = Some(meta);
                }
            }
            CertCloseStore(store, 0);
            chosen
        }
    }

    pub fn inspect_x509_cert(cert_der: &[u8]) -> Option<CertMetadata> {
        if cert_der.is_empty() {
            return None;
        }
        unsafe {
            let ctx = CertCreateCertificateContext(
                X509_ASN_ENCODING,
                cert_der.as_ptr(),
                cert_der.len() as u32,
            );
            if ctx.is_null() {
                return None;
            }
            let meta = extract_cert_metadata(ctx, std::ptr::null_mut());
            CertFreeCertificateContext(ctx);
            Some(meta)
        }
    }

    pub fn list_signing_certs() -> PdfResult<Vec<SigningCertInfo>> {
        let store_name = to_utf16_null("MY");
        let store = unsafe { CertOpenSystemStoreW(0, store_name.as_ptr()) };
        if store.is_null() {
            return Ok(Vec::new());
        }

        let mut out = Vec::new();
        let mut prev: *const CertContext = std::ptr::null();
        loop {
            let ctx = unsafe { CertEnumCertificatesInStore(store, prev) };
            if ctx.is_null() {
                break;
            }
            prev = ctx;
            if !cert_has_private_key(ctx) {
                continue;
            }
            let thumbprint = cert_thumbprint_hex(ctx);
            let subject_cn = cert_name_string(ctx, 0);
            let issuer_cn = cert_name_string(ctx, CERT_NAME_ISSUER_FLAG);
            let valid_until = cert_valid_until_iso(ctx);
            if !thumbprint.is_empty() {
                out.push(SigningCertInfo {
                    thumbprint,
                    subject_cn,
                    issuer_cn,
                    valid_until,
                });
            }
        }

        unsafe { CertCloseStore(store, 0) };
        Ok(out)
    }

    pub struct OwnedSigningCert {
        pub cert: *const CertContext,
        store: *mut c_void,
        temp_container: Option<(Vec<u16>, Vec<u16>)>,
    }

    impl OwnedSigningCert {
        pub fn subject_cn(&self) -> String {
            cert_name_string(self.cert, 0)
        }
    }

    impl Drop for OwnedSigningCert {
        fn drop(&mut self) {
            if !self.cert.is_null() {
                unsafe { CertFreeCertificateContext(self.cert) };
                self.cert = std::ptr::null();
            }
            if !self.store.is_null() {
                unsafe { CertCloseStore(self.store, 0) };
                self.store = std::ptr::null_mut();
            }
            if let Some((ref container, ref prov)) = self.temp_container {
                let mut tmp: usize = 0;
                unsafe {
                    let _ = CryptAcquireContextW(
                        &mut tmp,
                        container.as_ptr(),
                        prov.as_ptr(),
                        PROV_RSA_AES,
                        CRYPT_DELETEKEYSET,
                    );
                }
            }
        }
    }

    pub fn acquire_signing_cert(source: &SignCertSource) -> PdfResult<OwnedSigningCert> {
        match source {
            SignCertSource::WindowsStore { thumbprint } => {
                let target = thumbprint.trim().replace(' ', "").to_ascii_uppercase();
                if target.is_empty() {
                    return Err(PdfError::Other("Certificate thumbprint is empty".into()));
                }
                let store_name = to_utf16_null("MY");
                let store = unsafe { CertOpenSystemStoreW(0, store_name.as_ptr()) };
                if store.is_null() {
                    return Err(PdfError::Other("Failed to open Windows MY certificate store".into()));
                }
                let mut prev: *const CertContext = std::ptr::null();
                let mut found: *const CertContext = std::ptr::null();
                loop {
                    let ctx = unsafe { CertEnumCertificatesInStore(store, prev) };
                    if ctx.is_null() {
                        break;
                    }
                    prev = ctx;
                    if cert_thumbprint_hex(ctx).eq_ignore_ascii_case(&target) {
                        found = unsafe { CertDuplicateCertificateContext(ctx) };
                        unsafe { CertFreeCertificateContext(ctx) };
                        break;
                    }
                }
                if found.is_null() {
                    unsafe { CertCloseStore(store, 0) };
                    return Err(PdfError::Other(format!(
                        "Certificate with thumbprint '{}' not found in Windows MY store",
                        thumbprint
                    )));
                }
                Ok(OwnedSigningCert {
                    cert: found,
                    store,
                    temp_container: None,
                })
            }

            SignCertSource::PfxFile { pfx_path, password } => {
                let mut pfx_bytes = std::fs::read(pfx_path)?;
                let blob = CryptoApiBlob {
                    cb_data: pfx_bytes.len() as u32,
                    pb_data: pfx_bytes.as_mut_ptr(),
                };
                let w_pw = to_utf16_null(password);
                let store = unsafe { PFXImportCertStore(&blob, w_pw.as_ptr(), PKCS12_NO_PERSIST_KEY) };
                if store.is_null() {
                    let err = unsafe { GetLastError() };
                    return Err(PdfError::Other(format!(
                        "PFXImportCertStore failed (Win32 error 0x{:08X}). Check password or PFX file.",
                        err
                    )));
                }
                let mut prev: *const CertContext = std::ptr::null();
                let mut found: *const CertContext = std::ptr::null();
                loop {
                    let ctx = unsafe { CertEnumCertificatesInStore(store, prev) };
                    if ctx.is_null() {
                        break;
                    }
                    prev = ctx;
                    if cert_has_private_key(ctx) {
                        found = unsafe { CertDuplicateCertificateContext(ctx) };
                        unsafe { CertFreeCertificateContext(ctx) };
                        break;
                    }
                }
                if found.is_null() {
                    unsafe { CertCloseStore(store, 0) };
                    return Err(PdfError::Other(
                        "No certificate with private key found inside PFX file".into(),
                    ));
                }
                Ok(OwnedSigningCert {
                    cert: found,
                    store,
                    temp_container: None,
                })
            }

            SignCertSource::SelfSigned { common_name } => {
                let cn_clean = common_name.trim().replace('"', "'");
                let cn_final = if cn_clean.is_empty() {
                    "RustPDF Signer".to_string()
                } else {
                    cn_clean
                };
                let x500 = to_utf16_null(&format!("CN=\"{}\"", cn_final));
                let mut cb_encoded: u32 = 0;
                let ok1 = unsafe {
                    CertStrToNameW(
                        X509_ASN_ENCODING,
                        x500.as_ptr(),
                        CERT_X500_NAME_STR,
                        std::ptr::null_mut(),
                        std::ptr::null_mut(),
                        &mut cb_encoded,
                        std::ptr::null_mut(),
                    )
                };
                if ok1 == 0 || cb_encoded == 0 {
                    let err = unsafe { GetLastError() };
                    return Err(PdfError::Other(format!(
                        "CertStrToNameW failed (0x{:08X})",
                        err
                    )));
                }
                let mut encoded_name = vec![0u8; cb_encoded as usize];
                let ok2 = unsafe {
                    CertStrToNameW(
                        X509_ASN_ENCODING,
                        x500.as_ptr(),
                        CERT_X500_NAME_STR,
                        std::ptr::null_mut(),
                        encoded_name.as_mut_ptr(),
                        &mut cb_encoded,
                        std::ptr::null_mut(),
                    )
                };
                if ok2 == 0 {
                    let err = unsafe { GetLastError() };
                    return Err(PdfError::Other(format!(
                        "CertStrToNameW encode failed (0x{:08X})",
                        err
                    )));
                }

                let subject_blob = CryptoApiBlob {
                    cb_data: cb_encoded,
                    pb_data: encoded_name.as_mut_ptr(),
                };

                let mut container_w =
                    to_utf16_null(&format!("RustPDF_Tmp_{}", uuid::Uuid::new_v4()));
                let mut prov_w =
                    to_utf16_null("Microsoft Enhanced RSA and AES Cryptographic Provider");

                let key_prov_info = CryptKeyProvInfo {
                    pwsz_container_name: container_w.as_mut_ptr(),
                    pwsz_prov_name: prov_w.as_mut_ptr(),
                    dw_prov_type: PROV_RSA_AES,
                    dw_flags: 0,
                    c_prov_param: 0,
                    rg_prov_param: std::ptr::null_mut(),
                    dw_key_spec: AT_SIGNATURE,
                };

                let sig_alg = CryptAlgorithmIdentifier {
                    psz_obj_id: OID_RSA_SHA256.as_ptr() as *const c_char,
                    parameters: CryptoApiBlob {
                        cb_data: 0,
                        pb_data: std::ptr::null_mut(),
                    },
                };

                let start_st = current_utc_system_time();
                let mut end_st = start_st;
                end_st.w_year = end_st.w_year.saturating_add(5);

                let cert = unsafe {
                    CertCreateSelfSignCertificate(
                        0,
                        &subject_blob,
                        0,
                        &key_prov_info,
                        &sig_alg,
                        &start_st,
                        &end_st,
                        std::ptr::null(),
                    )
                };
                if cert.is_null() {
                    let err = unsafe { GetLastError() };
                    return Err(PdfError::Other(format!(
                        "CertCreateSelfSignCertificate failed (0x{:08X})",
                        err
                    )));
                }
                Ok(OwnedSigningCert {
                    cert,
                    store: std::ptr::null_mut(),
                    temp_container: Some((container_w, prov_w)),
                })
            }
        }
    }

    pub fn sign_detached_pkcs7(
        cert: &OwnedSigningCert,
        part1: &[u8],
        part2: &[u8],
    ) -> PdfResult<Vec<u8>> {
        let cert_arr = [cert.cert];
        let para = CryptSignMessagePara {
            cb_size: std::mem::size_of::<CryptSignMessagePara>() as u32,
            dw_msg_encoding_type: ENCODING,
            p_signing_cert: cert.cert,
            hash_algorithm: CryptAlgorithmIdentifier {
                psz_obj_id: OID_SHA256.as_ptr() as *const c_char,
                parameters: CryptoApiBlob {
                    cb_data: 0,
                    pb_data: std::ptr::null_mut(),
                },
            },
            pv_hash_aux_info: std::ptr::null_mut(),
            c_msg_cert: 1,
            rgp_msg_cert: cert_arr.as_ptr(),
            c_msg_crl: 0,
            rgp_msg_crl: std::ptr::null(),
            c_auth_attr: 0,
            rg_auth_attr: std::ptr::null(),
            c_unauth_attr: 0,
            rg_unauth_attr: std::ptr::null(),
            dw_flags: 0,
            dw_inner_content_type: 0,
        };

        let bufs = [part1.as_ptr(), part2.as_ptr()];
        let lens = [part1.len() as u32, part2.len() as u32];
        let mut cb_signed: u32 = 0;

        let ok1 = unsafe {
            CryptSignMessage(
                &para,
                1,
                2,
                bufs.as_ptr(),
                lens.as_ptr(),
                std::ptr::null_mut(),
                &mut cb_signed,
            )
        };
        if ok1 == 0 || cb_signed == 0 {
            let err = unsafe { GetLastError() };
            return Err(PdfError::Other(format!(
                "CryptSignMessage size query failed (0x{:08X})",
                err
            )));
        }

        let mut signed_der = vec![0u8; cb_signed as usize];
        let ok2 = unsafe {
            CryptSignMessage(
                &para,
                1,
                2,
                bufs.as_ptr(),
                lens.as_ptr(),
                signed_der.as_mut_ptr(),
                &mut cb_signed,
            )
        };
        if ok2 == 0 {
            let err = unsafe { GetLastError() };
            return Err(PdfError::Other(format!(
                "CryptSignMessage failed (0x{:08X})",
                err
            )));
        }
        signed_der.truncate(cb_signed as usize);
        Ok(signed_der)
    }

    pub fn verify_detached_pkcs7(
        der: &[u8],
        part1: &[u8],
        part2: &[u8],
    ) -> (bool, Option<CertMetadata>) {
        if der.is_empty() {
            return (false, None);
        }
        let para = CryptVerifyMessagePara {
            cb_size: std::mem::size_of::<CryptVerifyMessagePara>() as u32,
            dw_msg_and_cert_encoding_type: ENCODING,
            h_crypt_prov: 0,
            pfn_get_signer_certificate: std::ptr::null(),
            pv_get_arg: std::ptr::null_mut(),
        };
        let bufs = [part1.as_ptr(), part2.as_ptr()];
        let lens = [part1.len() as u32, part2.len() as u32];
        let mut signer_cert: *const CertContext = std::ptr::null();

        let ok = unsafe {
            CryptVerifyDetachedMessageSignature(
                &para,
                0,
                der.as_ptr(),
                der.len() as u32,
                2,
                bufs.as_ptr(),
                lens.as_ptr(),
                &mut signer_cert,
            )
        };
        let mut meta = inspect_cms_signer_cert(der);
        if !signer_cert.is_null() {
            if meta.is_none() {
                meta = Some(extract_cert_metadata(signer_cert, std::ptr::null_mut()));
            }
            unsafe { CertFreeCertificateContext(signer_cert) };
        }
        (ok != 0, meta)
    }

    pub fn verify_attached_cms(der: &[u8]) -> (bool, Option<Vec<u8>>, Option<CertMetadata>) {
        if der.is_empty() {
            return (false, None, None);
        }
        let para = CryptVerifyMessagePara {
            cb_size: std::mem::size_of::<CryptVerifyMessagePara>() as u32,
            dw_msg_and_cert_encoding_type: ENCODING,
            h_crypt_prov: 0,
            pfn_get_signer_certificate: std::ptr::null(),
            pv_get_arg: std::ptr::null_mut(),
        };
        let mut cb_decoded: u32 = 0;
        let ok1 = unsafe {
            CryptVerifyMessageSignature(
                &para,
                0,
                der.as_ptr(),
                der.len() as u32,
                std::ptr::null_mut(),
                &mut cb_decoded,
                std::ptr::null_mut(),
            )
        };
        let mut meta = inspect_cms_signer_cert(der);
        if ok1 == 0 {
            return (false, None, meta);
        }
        let mut decoded = vec![0u8; cb_decoded as usize];
        let mut signer_cert: *const CertContext = std::ptr::null();
        let ok2 = unsafe {
            CryptVerifyMessageSignature(
                &para,
                0,
                der.as_ptr(),
                der.len() as u32,
                decoded.as_mut_ptr(),
                &mut cb_decoded,
                &mut signer_cert,
            )
        };
        if !signer_cert.is_null() {
            if meta.is_none() {
                meta = Some(extract_cert_metadata(signer_cert, std::ptr::null_mut()));
            }
            unsafe { CertFreeCertificateContext(signer_cert) };
        }
        if ok2 == 0 {
            return (false, None, meta);
        }
        decoded.truncate(cb_decoded as usize);
        (true, Some(decoded), meta)
    }

    pub fn verify_x509_rsa_sha1(
        sig_raw: &[u8],
        cert_der: &[u8],
        part1: &[u8],
        part2: &[u8],
    ) -> (bool, Option<CertMetadata>) {
        let meta = inspect_x509_cert(cert_der);
        if sig_raw.is_empty() || cert_der.is_empty() {
            return (false, meta);
        }
        // Unwrap DER OCTET STRING if present (common in adbe.x509.rsa_sha1)
        let sig_bytes: &[u8] = if sig_raw.len() >= 2 && sig_raw[0] == 0x04 {
            let lb = sig_raw[1];
            if lb & 0x80 == 0 {
                let n = lb as usize;
                if 2 + n <= sig_raw.len() {
                    &sig_raw[2..2 + n]
                } else {
                    sig_raw
                }
            } else {
                let nlen = (lb & 0x7F) as usize;
                if nlen > 0 && nlen <= 4 && 2 + nlen <= sig_raw.len() {
                    let mut cl = 0usize;
                    for &b in &sig_raw[2..2 + nlen] {
                        cl = (cl << 8) | (b as usize);
                    }
                    if 2 + nlen + cl <= sig_raw.len() {
                        &sig_raw[2 + nlen..2 + nlen + cl]
                    } else {
                        sig_raw
                    }
                } else {
                    sig_raw
                }
            }
        } else {
            sig_raw
        };

        unsafe {
            let cert = CertCreateCertificateContext(
                X509_ASN_ENCODING,
                cert_der.as_ptr(),
                cert_der.len() as u32,
            );
            if cert.is_null() || (*cert).p_cert_info.is_null() {
                if !cert.is_null() {
                    CertFreeCertificateContext(cert);
                }
                return (false, meta);
            }
            let mut h_prov: usize = 0;
            if CryptAcquireContextW(
                &mut h_prov,
                std::ptr::null(),
                std::ptr::null(),
                PROV_RSA_AES,
                CRYPT_VERIFYCONTEXT,
            ) == 0
            {
                CertFreeCertificateContext(cert);
                return (false, meta);
            }
            let mut h_key: usize = 0;
            let imported = CryptImportPublicKeyInfo(
                h_prov,
                X509_ASN_ENCODING,
                &(*(*cert).p_cert_info).subject_public_key_info,
                &mut h_key,
            );
            if imported == 0 || h_key == 0 {
                CryptReleaseContext(h_prov, 0);
                CertFreeCertificateContext(cert);
                return (false, meta);
            }
            // CryptoAPI expects signature bytes in little-endian order
            let mut sig_le = sig_bytes.to_vec();
            sig_le.reverse();
            let mut verified = false;
            for alg_id in [CALG_SHA1, CALG_SHA_256] {
                let mut h_hash: usize = 0;
                if CryptCreateHash(h_prov, alg_id, 0, 0, &mut h_hash) != 0 && h_hash != 0 {
                    let h1 = if part1.is_empty() {
                        1
                    } else {
                        CryptHashData(h_hash, part1.as_ptr(), part1.len() as u32, 0)
                    };
                    let h2 = if part2.is_empty() {
                        1
                    } else {
                        CryptHashData(h_hash, part2.as_ptr(), part2.len() as u32, 0)
                    };
                    if h1 != 0
                        && h2 != 0
                        && CryptVerifySignatureW(
                            h_hash,
                            sig_le.as_ptr(),
                            sig_le.len() as u32,
                            h_key,
                            std::ptr::null(),
                            0,
                        ) != 0
                    {
                        verified = true;
                    }
                    CryptDestroyHash(h_hash);
                    if verified {
                        break;
                    }
                }
            }
            CryptDestroyKey(h_key);
            CryptReleaseContext(h_prov, 0);
            CertFreeCertificateContext(cert);
            (verified, meta)
        }
    }

    #[cfg(test)]
    pub fn sign_attached_cms_for_test(
        cert: &OwnedSigningCert,
        payload: &[u8],
    ) -> PdfResult<Vec<u8>> {
        let cert_arr = [cert.cert];
        let para = CryptSignMessagePara {
            cb_size: std::mem::size_of::<CryptSignMessagePara>() as u32,
            dw_msg_encoding_type: ENCODING,
            p_signing_cert: cert.cert,
            hash_algorithm: CryptAlgorithmIdentifier {
                psz_obj_id: OID_SHA256.as_ptr() as *const c_char,
                parameters: CryptoApiBlob {
                    cb_data: 0,
                    pb_data: std::ptr::null_mut(),
                },
            },
            pv_hash_aux_info: std::ptr::null_mut(),
            c_msg_cert: 1,
            rgp_msg_cert: cert_arr.as_ptr(),
            c_msg_crl: 0,
            rgp_msg_crl: std::ptr::null(),
            c_auth_attr: 0,
            rg_auth_attr: std::ptr::null(),
            c_unauth_attr: 0,
            rg_unauth_attr: std::ptr::null(),
            dw_flags: 0,
            dw_inner_content_type: 0,
        };
        let bufs = [payload.as_ptr()];
        let lens = [payload.len() as u32];
        let mut cb: u32 = 0;
        if unsafe {
            CryptSignMessage(
                &para,
                0,
                1,
                bufs.as_ptr(),
                lens.as_ptr(),
                std::ptr::null_mut(),
                &mut cb,
            )
        } == 0
            || cb == 0
        {
            return Err(PdfError::Other("CryptSignMessage(attached) size failed".into()));
        }
        let mut out = vec![0u8; cb as usize];
        if unsafe {
            CryptSignMessage(
                &para,
                0,
                1,
                bufs.as_ptr(),
                lens.as_ptr(),
                out.as_mut_ptr(),
                &mut cb,
            )
        } == 0
        {
            return Err(PdfError::Other("CryptSignMessage(attached) failed".into()));
        }
        out.truncate(cb as usize);
        Ok(out)
    }
}

#[cfg(not(windows))]
mod win_crypto {
    use super::*;
    #[derive(Debug, Clone, Default)]
    pub struct CertMetadata {
        pub signer_cn: String,
        pub issuer_cn: String,
        pub valid_from: String,
        pub valid_to: String,
        pub chain_trusted: bool,
    }
    pub struct SystemTime {
        pub w_year: u16,
        pub w_month: u16,
        pub w_day: u16,
        pub w_hour: u16,
        pub w_minute: u16,
        pub w_second: u16,
    }
    pub fn current_utc_system_time() -> SystemTime {
        SystemTime {
            w_year: 2026,
            w_month: 1,
            w_day: 1,
            w_hour: 0,
            w_minute: 0,
            w_second: 0,
        }
    }
    pub struct OwnedSigningCert;
    impl OwnedSigningCert {
        pub fn subject_cn(&self) -> String {
            String::new()
        }
    }
    pub fn list_signing_certs() -> PdfResult<Vec<SigningCertInfo>> {
        Ok(Vec::new())
    }
    pub fn acquire_signing_cert(_source: &SignCertSource) -> PdfResult<OwnedSigningCert> {
        Err(PdfError::Other(
            "Digital signing is only supported on Windows".into(),
        ))
    }
    pub fn sign_detached_pkcs7(
        _cert: &OwnedSigningCert,
        _part1: &[u8],
        _part2: &[u8],
    ) -> PdfResult<Vec<u8>> {
        Err(PdfError::Other(
            "Digital signing is only supported on Windows".into(),
        ))
    }
    pub fn compute_hash(_alg_name: &str, _parts: &[&[u8]]) -> Option<Vec<u8>> {
        None
    }
    pub fn inspect_cms_signer_cert(_der: &[u8]) -> Option<CertMetadata> {
        None
    }
    pub fn inspect_x509_cert(_cert_der: &[u8]) -> Option<CertMetadata> {
        None
    }
    pub fn verify_detached_pkcs7(
        _der: &[u8],
        _part1: &[u8],
        _part2: &[u8],
    ) -> (bool, Option<CertMetadata>) {
        (false, None)
    }
    pub fn verify_attached_cms(_der: &[u8]) -> (bool, Option<Vec<u8>>, Option<CertMetadata>) {
        (false, None, None)
    }
    pub fn verify_x509_rsa_sha1(
        _sig_raw: &[u8],
        _cert_der: &[u8],
        _part1: &[u8],
        _part2: &[u8],
    ) -> (bool, Option<CertMetadata>) {
        (false, None)
    }
}

pub fn list_signing_certs() -> PdfResult<Vec<SigningCertInfo>> {
    win_crypto::list_signing_certs()
}

fn draw_visual_signature_stamp(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    page_index: usize,
    rect: NormRect,
    signer_label: &str,
    reason: &str,
    location: &str,
    utc_display: &str,
    stamp_png_bytes: Option<&[u8]>,
) -> PdfResult<[f32; 4]> {
    let page = OwnedPage::load(api, doc.doc, page_index)?;
    let geom = page.geometry();
    let pdf_box = geom.norm_ui_rect_to_pdf(rect);
    let [l, b, r, t] = pdf_box;
    let w = (r - l).abs().max(24.0);
    let h = (t - b).abs().max(18.0);
    let (vis_w, vis_h) = if geom.rotation.rem_euclid(2) == 1 {
        (h, w)
    } else {
        (w, h)
    };

    // 1. Bordered background box
    let bg = unsafe { (api.fpdf_page_obj_create_new_rect)(l, b, w, h) };
    if !bg.is_null() {
        unsafe {
            (api.fpdf_page_obj_set_fill_color)(bg, 246, 249, 255, 235);
            (api.fpdf_page_obj_set_stroke_color)(bg, 37, 99, 235, 255);
            (api.fpdf_page_obj_set_stroke_width)(bg, 1.0);
            (api.fpdf_path_set_draw_mode)(bg, FPDF_FILLMODE_WINDING, 1);
            (api.fpdf_page_insert_object)(page.page, bg);
        }
    }

    // 2. Optional signature image in visual left 34% of box (upright under any /Rotate)
    let mut text_x_offset_frac = 0.04f32;
    if let Some(png) = stamp_png_bytes {
        if let Ok(rgba) = crate::image_decode::decode_image_to_rgba(png) {
            let (iw, ih) = rgba.dimensions();
            if iw > 0 && ih > 0 {
                let mut bgra = vec![0u8; (iw * ih * 4) as usize];
                for (i, px) in rgba.pixels().enumerate() {
                    let off = i * 4;
                    bgra[off] = px.0[2];
                    bgra[off + 1] = px.0[1];
                    bgra[off + 2] = px.0[0];
                    bgra[off + 3] = px.0[3];
                }
                let pad = 4.0f32.min(vis_h * 0.1);
                let slot_w = (vis_w * 0.34 - pad * 2.0).max(8.0);
                let slot_h = (vis_h - pad * 2.0).max(8.0);
                let aspect = iw as f32 / ih as f32;
                let (dw, dh) = if slot_w / slot_h > aspect {
                    (slot_h * aspect, slot_h)
                } else {
                    (slot_w, slot_w / aspect)
                };
                let dx_right = pad + (slot_w - dw) * 0.5;
                let dy_up = pad + (slot_h - dh) * 0.5;
                let (bl_x, bl_y) = geom.norm_ui_to_pdf_point(rect.x, rect.y + rect.h);
                let ((rx, ry), (ux, uy)) = geom.visual_basis();
                let mat_a = (dw * rx) as f64;
                let mat_b = (dw * ry) as f64;
                let mat_c = (dh * ux) as f64;
                let mat_d = (dh * uy) as f64;
                let mat_e = (bl_x + dx_right * rx + dy_up * ux) as f64;
                let mat_f = (bl_y + dx_right * ry + dy_up * uy) as f64;

                unsafe {
                    let bmp = (api.fpdf_bitmap_create_ex)(
                        iw as c_int,
                        ih as c_int,
                        FPDF_BITMAP_BGRA,
                        bgra.as_mut_ptr() as *mut c_void,
                        (iw * 4) as c_int,
                    );
                    if !bmp.is_null() {
                        let iobj = (api.fpdf_page_obj_new_image_obj)(doc.doc);
                        if !iobj.is_null() {
                            (api.fpdf_image_obj_set_bitmap)(std::ptr::null_mut(), 0, iobj, bmp);
                            (api.fpdf_image_obj_set_matrix)(
                                iobj, mat_a, mat_b, mat_c, mat_d, mat_e, mat_f,
                            );
                            (api.fpdf_page_insert_object)(page.page, iobj);
                            text_x_offset_frac = 0.38;
                        }
                        (api.fpdf_bitmap_destroy)(bmp);
                    }
                }
            }
        }
    }

    // 3. Text lines inside signature box
    let mut lines: Vec<(String, bool, [u8; 4])> = Vec::new();
    lines.push((
        format!("Digitally signed by {}", signer_label),
        true,
        [20, 45, 110, 255],
    ));
    if !reason.trim().is_empty() {
        lines.push((format!("Reason: {}", reason.trim()), false, [45, 55, 72, 255]));
    }
    if !location.trim().is_empty() {
        lines.push((
            format!("Location: {}", location.trim()),
            false,
            [45, 55, 72, 255],
        ));
    }
    lines.push((format!("Date: {}", utc_display), false, [75, 85, 99, 255]));

    let line_count = lines.len().max(1) as f32;
    let base_fs = ((vis_h * 0.72) / (line_count * 1.35)).clamp(6.0, 11.5);
    let line_step_norm = (rect.h * 0.82) / line_count;

    let bold_font_bytes = fonts::load_font_bytes("Arial", true, false).ok();
    let reg_font_bytes = fonts::load_font_bytes("Arial", false, false).ok();

    for (idx, (line, is_bold, color)) in lines.iter().enumerate() {
        let font_data = if *is_bold {
            bold_font_bytes.as_ref().or(reg_font_bytes.as_ref())
        } else {
            reg_font_bytes.as_ref().or(bold_font_bytes.as_ref())
        };
        let Some(fbytes) = font_data else {
            continue;
        };
        unsafe {
            let fnt = (api.fpdf_text_load_font)(
                doc.doc,
                fbytes.as_ptr(),
                fbytes.len() as c_uint,
                FPDF_FONT_TRUETYPE,
                1,
            );
            if fnt.is_null() {
                continue;
            }
            let fs = if *is_bold { base_fs * 1.08 } else { base_fs * 0.94 };
            let tobj = (api.fpdf_page_obj_create_text_obj)(doc.doc, fnt, fs);
            if !tobj.is_null() {
                let u16s = to_utf16_null(line);
                (api.fpdf_text_set_text)(tobj, u16s.as_ptr());
                (api.fpdf_page_obj_set_fill_color)(
                    tobj,
                    color[0] as c_uint,
                    color[1] as c_uint,
                    color[2] as c_uint,
                    color[3] as c_uint,
                );
                let nx = rect.x + rect.w * text_x_offset_frac;
                let ny = rect.y + rect.h * 0.14 + (idx as f32 + 0.75) * line_step_norm;
                let m = geom.upright_text_matrix(nx, ny, 0.0, 0.0, 0.0);
                let mat = FsMatrix {
                    a: m[0],
                    b: m[1],
                    c: m[2],
                    d: m[3],
                    e: m[4],
                    f: m[5],
                };
                (api.fpdf_page_obj_set_matrix)(tobj, &mat);
                (api.fpdf_page_insert_object)(page.page, tobj);
            }
            (api.fpdf_font_close)(fnt);
        }
    }

    unsafe {
        (api.fpdf_page_generate_content)(page.page);
    }
    Ok(pdf_box)
}

#[cfg(test)]
fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn encode_pdf_string(s: &str) -> Object {
    if s.is_ascii() {
        Object::String(s.as_bytes().to_vec(), StringFormat::Literal)
    } else {
        let mut out = Vec::with_capacity(2 + s.len() * 2);
        out.push(0xFE);
        out.push(0xFF);
        for u in s.encode_utf16() {
            out.extend_from_slice(&u.to_be_bytes());
        }
        Object::String(out, StringFormat::Literal)
    }
}

fn decode_pdf_string(obj: &Object) -> String {
    match obj {
        Object::String(bytes, _) => {
            if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
                let u16s: Vec<u16> = bytes[2..]
                    .chunks_exact(2)
                    .map(|c| u16::from_be_bytes([c[0], c[1]]))
                    .collect();
                String::from_utf16_lossy(&u16s)
            } else {
                String::from_utf8_lossy(bytes).to_string()
            }
        }
        Object::Name(n) => String::from_utf8_lossy(n).to_string(),
        _ => String::new(),
    }
}

/// Extract exact ASN.1 DER length of outer SEQUENCE to ignore trailing zero padding.
fn exact_der_slice(raw: &[u8]) -> &[u8] {
    if raw.len() < 2 || raw[0] != 0x30 {
        // Fallback: trim trailing zeros
        let end = raw.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        return &raw[..end];
    }
    let len_byte = raw[1];
    if len_byte & 0x80 == 0 {
        let total = 2 + (len_byte as usize);
        return &raw[..total.min(raw.len())];
    }
    let num_len_bytes = (len_byte & 0x7F) as usize;
    if num_len_bytes == 0 || num_len_bytes > 4 || 2 + num_len_bytes > raw.len() {
        let end = raw.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        return &raw[..end];
    }
    let mut content_len: usize = 0;
    for &b in &raw[2..2 + num_len_bytes] {
        content_len = (content_len << 8) | (b as usize);
    }
    let total = 2 + num_len_bytes + content_len;
    &raw[..total.min(raw.len())]
}

fn is_pdf_ws(b: u8) -> bool {
    matches!(b, 0x00 | 0x09 | 0x0A | 0x0C | 0x0D | 0x20)
}

fn is_pdf_delim_or_ws(b: u8) -> bool {
    is_pdf_ws(b)
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn trim_trailing_zeros(bytes: &[u8]) -> &[u8] {
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == 0 {
        end -= 1;
    }
    &bytes[..end]
}

pub(crate) fn contents_gap_matches(gap: &[u8], entry_contents: &[u8]) -> bool {
    let trimmed_entry = trim_trailing_zeros(entry_contents);
    if trimmed_entry.is_empty() {
        return false;
    }
    decode_pdf_contents_gap(gap)
        .map(|decoded| trim_trailing_zeros(&decoded) == trimmed_entry)
        .unwrap_or(false)
}

/// Decodes the raw PDF string token inside a signature's `ByteRange` gap (`pdf_bytes[l1..o2]`),
/// accepting a single hex string `<...>` or a single literal string `(...)` per ISO 32000-1 §7.3.4.
/// Returns `None` if the gap is not a single well-formed PDF string token.
fn decode_pdf_contents_gap(gap: &[u8]) -> Option<Vec<u8>> {
    let start = gap.iter().position(|&b| !is_pdf_ws(b))?;
    let end = gap.iter().rposition(|&b| !is_pdf_ws(b))?;
    if end <= start {
        return None;
    }
    let trimmed = &gap[start..=end];
    if trimmed[0] == b'<' && trimmed[trimmed.len() - 1] == b'>' {
        let mut nibbles = Vec::with_capacity(trimmed.len());
        for &b in &trimmed[1..trimmed.len() - 1] {
            if is_pdf_ws(b) {
                continue;
            }
            nibbles.push(hex_nibble(b)?);
        }
        if nibbles.len() % 2 == 1 {
            nibbles.push(0);
        }
        let mut out = Vec::with_capacity(nibbles.len() / 2);
        for pair in nibbles.chunks_exact(2) {
            out.push((pair[0] << 4) | pair[1]);
        }
        return Some(out);
    }
    if trimmed[0] == b'(' && trimmed[trimmed.len() - 1] == b')' {
        let mut out = Vec::with_capacity(trimmed.len());
        let mut depth = 0usize;
        let mut i = 0usize;
        while i < trimmed.len() {
            let b = trimmed[i];
            if i == 0 {
                depth = 1;
                i += 1;
                continue;
            }
            match b {
                b'\\' => {
                    i += 1;
                    if i >= trimmed.len() {
                        return None;
                    }
                    match trimmed[i] {
                        b'n' => {
                            out.push(b'\n');
                            i += 1;
                        }
                        b'r' => {
                            out.push(b'\r');
                            i += 1;
                        }
                        b't' => {
                            out.push(b'\t');
                            i += 1;
                        }
                        b'b' => {
                            out.push(0x08);
                            i += 1;
                        }
                        b'f' => {
                            out.push(0x0C);
                            i += 1;
                        }
                        b'(' => {
                            out.push(b'(');
                            i += 1;
                        }
                        b')' => {
                            out.push(b')');
                            i += 1;
                        }
                        b'\\' => {
                            out.push(b'\\');
                            i += 1;
                        }
                        b'\r' => {
                            i += 1;
                            if i < trimmed.len() && trimmed[i] == b'\n' {
                                i += 1;
                            }
                        }
                        b'\n' => {
                            i += 1;
                        }
                        c @ b'0'..=b'7' => {
                            let mut val = (c - b'0') as u16;
                            i += 1;
                            for _ in 0..2 {
                                if i < trimmed.len() && (b'0'..=b'7').contains(&trimmed[i]) {
                                    val = (val << 3) | ((trimmed[i] - b'0') as u16);
                                    i += 1;
                                } else {
                                    break;
                                }
                            }
                            out.push((val & 0xFF) as u8);
                        }
                        other => {
                            out.push(other);
                            i += 1;
                        }
                    }
                }
                b'(' => {
                    depth += 1;
                    out.push(b'(');
                    i += 1;
                }
                b')' => {
                    depth -= 1;
                    if depth == 0 {
                        // Must end strictly at the final byte of `trimmed`
                        return if i == trimmed.len() - 1 {
                            Some(out)
                        } else {
                            None
                        };
                    }
                    out.push(b')');
                    i += 1;
                }
                b'\r' => {
                    // ISO 32000-1 §7.3.4.2: unescaped CR or CRLF normalizes to LF
                    out.push(b'\n');
                    i += 1;
                    if i < trimmed.len() && trimmed[i] == b'\n' {
                        i += 1;
                    }
                }
                other => {
                    out.push(other);
                    i += 1;
                }
            }
        }
        return None;
    }
    None
}

fn skip_pdf_ws_and_comments(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if is_pdf_ws(bytes[i]) {
            i += 1;
        } else if bytes[i] == b'%' {
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
        } else {
            break;
        }
    }
    i
}

fn read_pdf_name(bytes: &[u8], i: usize) -> Option<(Vec<u8>, usize)> {
    if i >= bytes.len() || bytes[i] != b'/' {
        return None;
    }
    let mut p = i + 1;
    let mut name = Vec::new();
    while p < bytes.len() && !is_pdf_delim_or_ws(bytes[p]) {
        if bytes[p] == b'#' && p + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[p + 1]), hex_nibble(bytes[p + 2])) {
                name.push((hi << 4) | lo);
                p += 3;
                continue;
            }
        }
        name.push(bytes[p]);
        p += 1;
    }
    Some((name, p))
}

fn skip_pdf_literal_string(bytes: &[u8], i: usize) -> Option<usize> {
    if i >= bytes.len() || bytes[i] != b'(' {
        return None;
    }
    let mut p = i + 1;
    let mut depth = 1usize;
    while p < bytes.len() {
        match bytes[p] {
            b'\\' => {
                p = p.saturating_add(2);
            }
            b'(' => {
                depth += 1;
                p += 1;
            }
            b')' => {
                depth -= 1;
                p += 1;
                if depth == 0 {
                    return Some(p);
                }
            }
            _ => p += 1,
        }
    }
    None
}

fn skip_pdf_hex_string(bytes: &[u8], i: usize) -> Option<usize> {
    if i >= bytes.len() || bytes[i] != b'<' {
        return None;
    }
    let mut p = i + 1;
    while p < bytes.len() {
        if bytes[p] == b'>' {
            return Some(p + 1);
        }
        p += 1;
    }
    None
}

fn skip_pdf_value(bytes: &[u8], i: usize, depth: usize) -> Option<usize> {
    if depth > 32 || i >= bytes.len() {
        return None;
    }
    match bytes[i] {
        b'(' => skip_pdf_literal_string(bytes, i),
        b'<' if i + 1 < bytes.len() && bytes[i + 1] == b'<' => {
            let mut p = i + 2;
            loop {
                p = skip_pdf_ws_and_comments(bytes, p);
                if p + 1 < bytes.len() && bytes[p] == b'>' && bytes[p + 1] == b'>' {
                    return Some(p + 2);
                }
                let (_, next_p) = read_pdf_name(bytes, p)?;
                p = skip_pdf_ws_and_comments(bytes, next_p);
                p = skip_pdf_value(bytes, p, depth + 1)?;
            }
        }
        b'<' => skip_pdf_hex_string(bytes, i),
        b'[' => {
            let mut p = i + 1;
            loop {
                p = skip_pdf_ws_and_comments(bytes, p);
                if p >= bytes.len() {
                    return None;
                }
                if bytes[p] == b']' {
                    return Some(p + 1);
                }
                p = skip_pdf_value(bytes, p, depth + 1)?;
            }
        }
        b'/' => read_pdf_name(bytes, i).map(|(_, p)| p),
        _ => {
            let mut p = i;
            while p < bytes.len() && !is_pdf_delim_or_ws(bytes[p]) {
                p += 1;
            }
            if p == i {
                return None;
            }
            let tok1 = &bytes[i..p];
            // Check for indirect object reference `N G R`
            if tok1.iter().all(|b| b.is_ascii_digit()) {
                let p2_start = skip_pdf_ws_and_comments(bytes, p);
                let mut p2_end = p2_start;
                while p2_end < bytes.len() && !is_pdf_delim_or_ws(bytes[p2_end]) {
                    p2_end += 1;
                }
                if p2_end > p2_start && bytes[p2_start..p2_end].iter().all(|b| b.is_ascii_digit()) {
                    let p3_start = skip_pdf_ws_and_comments(bytes, p2_end);
                    let mut p3_end = p3_start;
                    while p3_end < bytes.len() && !is_pdf_delim_or_ws(bytes[p3_end]) {
                        p3_end += 1;
                    }
                    if &bytes[p3_start..p3_end] == b"R" {
                        return Some(p3_end);
                    }
                }
            }
            Some(p)
        }
    }
}

/// Checks whether an indirect object header `"{id} {gen} obj"` at `obj_off` opens a `/Type /Sig`
/// dictionary whose top-level `/Contents` and `/ByteRange` entries match the exact placeholder
/// byte slices. Because it tokenizes top-level dictionary entries, collisions inside `/Reason`,
/// `/Location`, `/Name`, or other objects are impossible.
fn parse_sig_dict_placeholders_at(
    pdf_bytes: &[u8],
    obj_off: usize,
    header_len: usize,
    contents_needle: &[u8],
    br_needle: &[u8],
) -> Option<(usize, usize)> {
    let after_hdr = obj_off + header_len;
    if after_hdr < pdf_bytes.len() && !is_pdf_delim_or_ws(pdf_bytes[after_hdr]) {
        return None;
    }
    let mut p = skip_pdf_ws_and_comments(pdf_bytes, after_hdr);
    if p + 1 >= pdf_bytes.len() || pdf_bytes[p] != b'<' || pdf_bytes[p + 1] != b'<' {
        return None;
    }
    p += 2;

    let mut is_sig = false;
    let mut contents_pos: Option<usize> = None;
    let mut br_pos: Option<usize> = None;

    loop {
        p = skip_pdf_ws_and_comments(pdf_bytes, p);
        if p + 1 < pdf_bytes.len() && pdf_bytes[p] == b'>' && pdf_bytes[p + 1] == b'>' {
            break;
        }
        let (key, next_p) = read_pdf_name(pdf_bytes, p)?;
        let val_start = skip_pdf_ws_and_comments(pdf_bytes, next_p);
        let val_end = skip_pdf_value(pdf_bytes, val_start, 0)?;
        if key == b"Type" {
            if let Some((t_name, _)) = read_pdf_name(pdf_bytes, val_start) {
                if t_name == b"Sig" {
                    is_sig = true;
                }
            }
        } else if key == b"Contents" && &pdf_bytes[val_start..val_end] == contents_needle {
            contents_pos = Some(val_start);
        } else if key == b"ByteRange" && &pdf_bytes[val_start..val_end] == br_needle {
            br_pos = Some(val_start);
        }
        p = val_end;
    }

    if is_sig {
        Some((contents_pos?, br_pos?))
    } else {
        None
    }
}

/// Locates the exact byte offsets of `/Contents` and `/ByteRange` placeholder values strictly
/// inside the newly serialized indirect object `sig_id` at or after `min_offset`. Works uniformly
/// for classic `xref` tables, `/Type /XRef` cross-reference streams, and hybrid-reference PDFs.
fn locate_sig_dict_placeholders(
    pdf_bytes: &[u8],
    sig_id: ObjectId,
    min_offset: usize,
    contents_needle: &[u8],
    br_needle: &[u8],
) -> PdfResult<(usize, usize)> {
    let header = format!("{} {} obj", sig_id.0, sig_id.1);
    let hdr = header.as_bytes();
    if min_offset >= pdf_bytes.len() || hdr.len() > pdf_bytes.len() - min_offset {
        return Err(PdfError::Other(
            "Signature object offset outside newly written region".into(),
        ));
    }

    let search = &pdf_bytes[min_offset..];
    let mut pos = 0usize;
    let mut found: Option<(usize, usize)> = None;
    while pos + hdr.len() <= search.len() {
        let Some(rel) = search[pos..].windows(hdr.len()).position(|w| w == hdr) else {
            break;
        };
        let abs_off = min_offset + pos + rel;
        let line_start = abs_off == min_offset
            || abs_off == 0
            || pdf_bytes[abs_off - 1] == b'\n'
            || pdf_bytes[abs_off - 1] == b'\r';
        if line_start {
            if let Some(pair) = parse_sig_dict_placeholders_at(
                pdf_bytes,
                abs_off,
                hdr.len(),
                contents_needle,
                br_needle,
            ) {
                found = Some(pair);
            }
        }
        pos += rel + hdr.len();
    }

    found.ok_or_else(|| {
        PdfError::Other(format!(
            "Failed to locate /Contents and /ByteRange placeholders in signature object {} {}",
            sig_id.0, sig_id.1
        ))
    })
}

/// Fast byte scan used ONLY as a secondary fallback when PDFium reports zero signatures
/// (e.g., an unlinked `/DocTimeStamp` or signature dictionary outside `/AcroForm /Fields`).
/// Never scans for `/ObjStm` or generic `/...#XX` names, so normal PDFs never trigger `lopdf`.
fn has_extra_sig_markers(bytes: &[u8]) -> bool {
    bytes.windows(10).any(|w| w == b"/ByteRange")
        || bytes.windows(12).any(|w| w == b"DocTimeStamp")
}

#[cfg(test)]
pub(crate) static LOPDF_SIG_SCAN_COUNT: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

fn lopdf_doc_has_signatures(bytes: &[u8], password: Option<&str>) -> bool {
    #[cfg(test)]
    LOPDF_SIG_SCAN_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let Some(lo_doc) = load_lopdf_for_verify(bytes, password) else {
        return false;
    };
    lo_doc.objects.values().any(|obj| {
        let Ok(dict) = obj.as_dict() else {
            return false;
        };
        let is_sig_type = dict
            .get(b"Type")
            .ok()
            .and_then(|v| v.as_name().ok())
            .map(|n| n == b"Sig" || n == b"DocTimeStamp")
            .unwrap_or(false);
        let has_br_and_contents =
            dict.get(b"ByteRange").is_ok() && dict.get(b"Contents").is_ok();
        is_sig_type || has_br_and_contents
    })
}

/// Returns `true` if `bytes` already contain at least one digital signature or `DocTimeStamp`.
/// Checks PDFium first (O(1) and handles hex-escaped names / `/ObjStm` natively); falls back
/// to `lopdf` ONLY when PDFium reports zero signatures AND raw bytes contain `/ByteRange` or
/// `DocTimeStamp`.
pub fn pdf_has_signatures(bytes: &[u8], password: Option<&str>) -> bool {
    let pdfium_has = crate::pdfium_ffi::with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, bytes.to_vec(), password)?;
        Ok(doc.has_signatures())
    })
    .unwrap_or(false);
    if pdfium_has {
        return true;
    }
    if !has_extra_sig_markers(bytes) {
        return false;
    }
    lopdf_doc_has_signatures(bytes, password)
}

/// Reuses an already-opened PDFium `OwnedDoc` (safe inside `with_pdfium` without re-locking).
pub(crate) fn pdf_has_signatures_with_doc(
    doc: &OwnedDoc,
    bytes: &[u8],
    password: Option<&str>,
) -> bool {
    if doc.has_signatures() {
        return true;
    }
    if !has_extra_sig_markers(bytes) {
        return false;
    }
    lopdf_doc_has_signatures(bytes, password)
}

/// Deep-clones a PDF object graph from `src` into `dst` (e.g. a scratch visual-stamp PDF's
/// `/Resources` into `inc.new_document`), assigning fresh `ObjectId`s so nothing collides with
/// existing object numbers in the target document.
fn deep_clone_object_into(
    src: &Document,
    dst: &mut Document,
    obj: &Object,
    map: &mut HashMap<ObjectId, ObjectId>,
) -> Object {
    match obj {
        Object::Reference(old_id) => {
            if let Some(&mapped) = map.get(old_id) {
                return Object::Reference(mapped);
            }
            let Some(target) = src.objects.get(old_id) else {
                return Object::Null;
            };
            let new_id = dst.new_object_id();
            map.insert(*old_id, new_id);
            let cloned = deep_clone_object_into(src, dst, target, map);
            dst.objects.insert(new_id, cloned);
            Object::Reference(new_id)
        }
        Object::Array(items) => Object::Array(
            items
                .iter()
                .map(|it| deep_clone_object_into(src, dst, it, map))
                .collect(),
        ),
        Object::Dictionary(dict) => {
            let mut out = Dictionary::new();
            for (k, v) in dict.iter() {
                if k.as_slice() == b"Parent" || k.as_slice() == b"P" {
                    continue;
                }
                out.set(k.clone(), deep_clone_object_into(src, dst, v, map));
            }
            Object::Dictionary(out)
        }
        Object::Stream(stream) => {
            let mut new_dict = Dictionary::new();
            for (k, v) in stream.dict.iter() {
                if k.as_slice() == b"Parent" || k.as_slice() == b"P" {
                    continue;
                }
                new_dict.set(k.clone(), deep_clone_object_into(src, dst, v, map));
            }
            Object::Stream(lopdf::Stream::new(new_dict, stream.content.clone()))
        }
        other => other.clone(),
    }
}

/// Builds a self-contained Signature Widget normal appearance (`/AP << /N ... >>`) Form XObject
/// inside `inc.new_document` using the exact same visual stamp layout as `draw_visual_signature_stamp`,
/// without modifying the target page's `/Contents` stream.
#[allow(clippy::too_many_arguments)]
fn build_signature_ap_form(
    api: &PdfiumApi,
    inc: &mut lopdf::IncrementalDocument,
    pdf_box: [f32; 4],
    page_rot: i32,
    signer_label: &str,
    reason: &str,
    location: &str,
    utc_display: &str,
    stamp_png_bytes: Option<&[u8]>,
) -> PdfResult<ObjectId> {
    let w = (pdf_box[2] - pdf_box[0]).abs().max(24.0);
    let h = (pdf_box[3] - pdf_box[1]).abs().max(18.0);

    // Render the visual stamp onto a 1-page scratch PDF of exact widget dimensions.
    let scratch_doc = OwnedDoc::new_empty(api)?;
    let scratch_page = unsafe { (api.fpdf_page_new)(scratch_doc.doc, 0, w as f64, h as f64) };
    if scratch_page.is_null() {
        return Err(PdfError::Other("Failed to create scratch page for signature AP".into()));
    }
    if page_rot != 0 {
        unsafe { (api.fpdf_page_set_rotation)(scratch_page, page_rot) };
    }
    unsafe { (api.fpdf_close_page)(scratch_page) };

    draw_visual_signature_stamp(
        api,
        &scratch_doc,
        0,
        NormRect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 },
        signer_label,
        reason,
        location,
        utc_display,
        stamp_png_bytes,
    )?;
    let scratch_bytes = scratch_doc.save_to_bytes_full()?;
    drop(scratch_doc);

    let scratch_lo = Document::load_mem(&scratch_bytes)
        .map_err(|e| PdfError::Other(format!("Failed to load scratch AP PDF: {e}")))?;
    let scratch_page_id = *scratch_lo
        .get_pages()
        .get(&1)
        .ok_or_else(|| PdfError::Other("Scratch AP PDF has no page".into()))?;
    let content = scratch_lo.get_page_content(scratch_page_id);

    let mut id_map: HashMap<ObjectId, ObjectId> = HashMap::new();
    let cloned_resources = scratch_lo
        .get_dictionary(scratch_page_id)
        .ok()
        .and_then(|d| d.get(b"Resources").ok())
        .map(|res| deep_clone_object_into(&scratch_lo, &mut inc.new_document, res, &mut id_map))
        .unwrap_or_else(|| Object::Dictionary(Dictionary::new()));

    let mut form_dict = Dictionary::new();
    form_dict.set(b"Type", Object::Name(b"XObject".to_vec()));
    form_dict.set(b"Subtype", Object::Name(b"Form".to_vec()));
    form_dict.set(b"FormType", Object::Integer(1));
    form_dict.set(
        b"BBox",
        Object::Array(vec![
            Object::Real(0.0),
            Object::Real(0.0),
            Object::Real(w),
            Object::Real(h),
        ]),
    );
    form_dict.set(b"Resources", cloned_resources);
    let mut form_stream = lopdf::Stream::new(form_dict, content);
    let _ = form_stream.compress();
    Ok(inc.new_document.add_object(Object::Stream(form_stream)))
}

/// Appends a new digital signature as a strict PDF incremental update onto `orig_bytes`,
/// preserving every byte of `orig_bytes` verbatim (so all existing signatures stay valid and
/// recoverable) and preserving any existing PDF encryption via `lopdf::IncrementalDocument`.
///
/// The visual signature stamp is placed in the widget's `/AP << /N ... >>` appearance Form XObject
/// rather than altering the page `/Contents` stream, so prior signatures classify this revision as
/// `subsequent_signatures` rather than `content_modified`.
pub fn sign_pdf_bytes_incremental(
    api: &PdfiumApi,
    orig_bytes: &[u8],
    req: &SignPdfReq,
    password: Option<&str>,
) -> PdfResult<Vec<u8>> {
    let cert = win_crypto::acquire_signing_cert(&req.source)?;
    let cert_cn = cert.subject_cn();
    let signer_label = if req.signer_label.trim().is_empty() {
        if cert_cn.is_empty() {
            "Digital Signer".to_string()
        } else {
            cert_cn.clone()
        }
    } else {
        req.signer_label.trim().to_string()
    };

    let st = win_crypto::current_utc_system_time();
    let pdf_date = format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        st.w_year, st.w_month, st.w_day, st.w_hour, st.w_minute, st.w_second
    );
    let utc_display = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        st.w_year, st.w_month, st.w_day, st.w_hour, st.w_minute, st.w_second
    );

    // 1. Read target page geometry via PDFium without rewriting the document
    let (pdf_box, page_rot) = {
        let doc = OwnedDoc::from_bytes(api, orig_bytes.to_vec(), password)?;
        let page = OwnedPage::load(api, doc.doc, req.page_index)?;
        let geom = page.geometry();
        (geom.norm_ui_rect_to_pdf(req.rect), geom.rotation)
    };

    // 2. Open as IncrementalDocument (preserves encryption_state + encrypt_object_id when encrypted)
    let mut inc = crate::security::load_incremental_doc_with_api(api, orig_bytes, password)?;

    let pages_map = inc.get_prev_documents().get_pages();
    let page_num = (req.page_index + 1) as u32;
    let page_id = *pages_map
        .get(&page_num)
        .ok_or_else(|| PdfError::PageOutOfRange(req.page_index, pages_map.len()))?;

    // Collect existing signature field names so the new field name is guaranteed unique
    let mut existing_names: HashSet<String> = HashSet::new();
    let mut existing_sig_count = 0usize;
    for obj in inc.get_prev_documents().objects.values() {
        if let Ok(d) = obj.as_dict() {
            if d.get(b"Type")
                .ok()
                .and_then(|v| v.as_name().ok())
                .map(|n| n == b"Sig")
                .unwrap_or(false)
            {
                existing_sig_count += 1;
            }
            if let Ok(t) = d.get(b"T") {
                let s = decode_pdf_string(t);
                if !s.is_empty() {
                    existing_names.insert(s);
                }
            }
        }
    }
    let mut seq = existing_sig_count + 1;
    let field_name = loop {
        let cand = format!("Signature{seq}");
        if !existing_names.contains(&cand) {
            break cand;
        }
        seq += 1;
    };

    // 3. Build visual appearance Form XObject (/AP << /N ap_form_id >>)
    let ap_form_id = build_signature_ap_form(
        api,
        &mut inc,
        pdf_box,
        page_rot,
        &signer_label,
        &req.reason,
        &req.location,
        &utc_display,
        req.stamp_png_bytes.as_deref(),
    )?;

    // 4. Build /Type /Sig dictionary with placeholders
    let mut sig_dict = Dictionary::new();
    sig_dict.set(b"Type", Object::Name(b"Sig".to_vec()));
    sig_dict.set(b"Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
    sig_dict.set(b"SubFilter", Object::Name(b"adbe.pkcs7.detached".to_vec()));
    sig_dict.set(b"Name", encode_pdf_string(&signer_label));
    sig_dict.set(b"M", Object::String(pdf_date.into_bytes(), StringFormat::Literal));
    if !req.reason.trim().is_empty() {
        sig_dict.set(b"Reason", encode_pdf_string(req.reason.trim()));
    }
    if !req.location.trim().is_empty() {
        sig_dict.set(b"Location", encode_pdf_string(req.location.trim()));
    }
    sig_dict.set(
        b"ByteRange",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
        ]),
    );
    sig_dict.set(
        b"Contents",
        Object::String(vec![0u8; SIG_CONTENTS_BYTES], StringFormat::Hexadecimal),
    );
    let sig_id = inc.new_document.add_object(sig_dict);

    // 5. Build Signature Widget with /AP << /N ap_form_id >>
    let mut ap_dict = Dictionary::new();
    ap_dict.set(b"N", Object::Reference(ap_form_id));

    let mut widget_dict = Dictionary::new();
    widget_dict.set(b"Type", Object::Name(b"Annot".to_vec()));
    widget_dict.set(b"Subtype", Object::Name(b"Widget".to_vec()));
    widget_dict.set(b"FT", Object::Name(b"Sig".to_vec()));
    widget_dict.set(b"T", encode_pdf_string(&field_name));
    widget_dict.set(b"V", Object::Reference(sig_id));
    widget_dict.set(b"P", Object::Reference(page_id));
    widget_dict.set(
        b"Rect",
        Object::Array(vec![
            Object::Real(pdf_box[0]),
            Object::Real(pdf_box[1]),
            Object::Real(pdf_box[2]),
            Object::Real(pdf_box[3]),
        ]),
    );
    widget_dict.set(b"F", Object::Integer(132));
    widget_dict.set(b"AP", Object::Dictionary(ap_dict));
    let widget_id = inc.new_document.add_object(widget_dict);

    // 6. Attach widget to page's /Annots (cloning only what changed)
    let existing_annots = inc
        .get_prev_documents()
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Annots").ok())
        .cloned();
    match existing_annots {
        Some(Object::Reference(annots_ref)) => {
            inc.opt_clone_object_to_new_document(annots_ref)
                .map_err(|e| PdfError::Other(format!("Failed to clone /Annots array: {e}")))?;
            if let Ok(Object::Array(arr)) = inc.new_document.get_object_mut(annots_ref) {
                arr.push(Object::Reference(widget_id));
            } else {
                inc.opt_clone_object_to_new_document(page_id)
                    .map_err(|e| PdfError::Other(format!("Failed to clone page dict: {e}")))?;
                if let Ok(page_dict) = inc.new_document.get_dictionary_mut(page_id) {
                    page_dict.set(b"Annots", Object::Array(vec![Object::Reference(widget_id)]));
                }
            }
        }
        Some(Object::Array(mut arr)) => {
            arr.push(Object::Reference(widget_id));
            inc.opt_clone_object_to_new_document(page_id)
                .map_err(|e| PdfError::Other(format!("Failed to clone page dict: {e}")))?;
            if let Ok(page_dict) = inc.new_document.get_dictionary_mut(page_id) {
                page_dict.set(b"Annots", Object::Array(arr));
            }
        }
        _ => {
            inc.opt_clone_object_to_new_document(page_id)
                .map_err(|e| PdfError::Other(format!("Failed to clone page dict: {e}")))?;
            if let Ok(page_dict) = inc.new_document.get_dictionary_mut(page_id) {
                page_dict.set(b"Annots", Object::Array(vec![Object::Reference(widget_id)]));
            }
        }
    }

    // 7. Attach widget to Catalog's /AcroForm
    let root_id = inc
        .get_prev_documents()
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .map_err(|e| PdfError::Other(format!("Missing /Root in trailer: {e}")))?;
    let existing_acro = inc
        .get_prev_documents()
        .get_dictionary(root_id)
        .ok()
        .and_then(|d| d.get(b"AcroForm").ok())
        .cloned();

    match existing_acro {
        Some(Object::Reference(acro_id)) => {
            inc.opt_clone_object_to_new_document(acro_id)
                .map_err(|e| PdfError::Other(format!("Failed to clone /AcroForm: {e}")))?;
            let existing_fields_ref = inc
                .new_document
                .get_dictionary(acro_id)
                .ok()
                .and_then(|d| d.get(b"Fields").ok())
                .and_then(|o| o.as_reference().ok());
            if let Some(fields_id) = existing_fields_ref {
                inc.opt_clone_object_to_new_document(fields_id)
                    .map_err(|e| PdfError::Other(format!("Failed to clone /Fields: {e}")))?;
                if let Ok(Object::Array(fields)) = inc.new_document.get_object_mut(fields_id) {
                    fields.push(Object::Reference(widget_id));
                }
                if let Ok(acro_dict) = inc.new_document.get_dictionary_mut(acro_id) {
                    acro_dict.set(b"SigFlags", Object::Integer(3));
                }
            } else if let Ok(acro_dict) = inc.new_document.get_dictionary_mut(acro_id) {
                acro_dict.set(b"SigFlags", Object::Integer(3));
                match acro_dict.get_mut(b"Fields") {
                    Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                    _ => acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)])),
                }
            }
        }
        Some(Object::Dictionary(mut acro_dict)) => {
            acro_dict.set(b"SigFlags", Object::Integer(3));
            let existing_fields_ref = acro_dict
                .get(b"Fields")
                .ok()
                .and_then(|o| o.as_reference().ok());
            if let Some(fields_id) = existing_fields_ref {
                inc.opt_clone_object_to_new_document(fields_id)
                    .map_err(|e| PdfError::Other(format!("Failed to clone /Fields: {e}")))?;
                if let Ok(Object::Array(fields)) = inc.new_document.get_object_mut(fields_id) {
                    fields.push(Object::Reference(widget_id));
                }
            } else {
                match acro_dict.get_mut(b"Fields") {
                    Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                    _ => acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)])),
                }
            }
            inc.opt_clone_object_to_new_document(root_id)
                .map_err(|e| PdfError::Other(format!("Failed to clone /Root: {e}")))?;
            if let Ok(root_dict) = inc.new_document.get_dictionary_mut(root_id) {
                root_dict.set(b"AcroForm", Object::Dictionary(acro_dict));
            }
        }
        _ => {
            let mut acro_dict = Dictionary::new();
            acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)]));
            acro_dict.set(b"SigFlags", Object::Integer(3));
            let acro_id = inc.new_document.add_object(acro_dict);
            inc.opt_clone_object_to_new_document(root_id)
                .map_err(|e| PdfError::Other(format!("Failed to clone /Root: {e}")))?;
            if let Ok(root_dict) = inc.new_document.get_dictionary_mut(root_id) {
                root_dict.set(b"AcroForm", Object::Reference(acro_id));
            }
        }
    }

    // 8. Serialize incremental update (preserves orig_bytes verbatim and encrypts new objects if needed)
    let mut pdf_bytes = Vec::with_capacity(orig_bytes.len() + SIG_CONTENTS_BYTES * 2 + 16384);
    inc.save_to(&mut pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf incremental sign save_to failed: {e}")))?;

    if !pdf_bytes.starts_with(orig_bytes) {
        return Err(PdfError::Other(
            "Incremental signature did not preserve original signed PDF prefix".into(),
        ));
    }
    let append_start = orig_bytes.len();

    // 9. Locate placeholders strictly inside the newly serialized `sig_id` dictionary
    let hex_len = SIG_CONTENTS_BYTES * 2;
    let mut contents_needle = Vec::with_capacity(hex_len + 2);
    contents_needle.push(b'<');
    contents_needle.resize(hex_len + 1, b'0');
    contents_needle.push(b'>');
    let br_needle = BYTE_RANGE_PLACEHOLDER.as_bytes();

    let (contents_start, br_pos) = locate_sig_dict_placeholders(
        &pdf_bytes,
        sig_id,
        append_start,
        &contents_needle,
        br_needle,
    )?;
    let contents_end = contents_start + contents_needle.len();

    let r1_len = contents_start;
    let r2_off = contents_end;
    let r2_len = pdf_bytes.len() - contents_end;
    let mut br_real = format!("[0 {} {} {}]", r1_len, r2_off, r2_len);
    if br_real.len() > br_needle.len() {
        return Err(PdfError::Other("Formatted ByteRange exceeds placeholder".into()));
    }
    while br_real.len() < br_needle.len() {
        br_real.push(' ');
    }
    pdf_bytes[br_pos..br_pos + br_needle.len()].copy_from_slice(br_real.as_bytes());

    // 10. Sign the exact ByteRange slices with CryptSignMessage (detached SHA-256 CMS)
    let der = win_crypto::sign_detached_pkcs7(
        &cert,
        &pdf_bytes[0..contents_start],
        &pdf_bytes[contents_end..],
    )?;
    if der.len() > SIG_CONTENTS_BYTES {
        return Err(PdfError::Other(format!(
            "PKCS#7 signature ({} bytes) exceeds reserved {} bytes",
            der.len(),
            SIG_CONTENTS_BYTES
        )));
    }

    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let hex_dst = &mut pdf_bytes[contents_start + 1..contents_start + 1 + der.len() * 2];
    for (i, &byte) in der.iter().enumerate() {
        hex_dst[i * 2] = HEX[(byte >> 4) as usize];
        hex_dst[i * 2 + 1] = HEX[(byte & 0x0F) as usize];
    }

    // 11. Verify PDFium can reopen the result cleanly with the original password
    let open_pw = if crate::security::is_pdf_encrypted_with_api(api, &pdf_bytes) {
        password
    } else {
        None
    };
    let _verify_open = OwnedDoc::from_bytes(api, pdf_bytes.clone(), open_pw)?;
    Ok(pdf_bytes)
}

pub fn sign_pdf_bytes(
    api: &PdfiumApi,
    clean_pdf_bytes: &[u8],
    req: &SignPdfReq,
) -> PdfResult<Vec<u8>> {
    sign_pdf_bytes_with_protection(api, clean_pdf_bytes, req, None, None)
}

pub fn sign_pdf_bytes_with_protection(
    api: &PdfiumApi,
    clean_pdf_bytes: &[u8],
    req: &SignPdfReq,
    protection: Option<&crate::security::PdfProtection>,
    verify_password: Option<&str>,
) -> PdfResult<Vec<u8>> {
    let cert = win_crypto::acquire_signing_cert(&req.source)?;
    let cert_cn = cert.subject_cn();
    let signer_label = if req.signer_label.trim().is_empty() {
        if cert_cn.is_empty() {
            "Digital Signer".to_string()
        } else {
            cert_cn.clone()
        }
    } else {
        req.signer_label.trim().to_string()
    };

    let st = win_crypto::current_utc_system_time();
    let pdf_date = format!(
        "D:{:04}{:02}{:02}{:02}{:02}{:02}Z",
        st.w_year, st.w_month, st.w_day, st.w_hour, st.w_minute, st.w_second
    );
    let utc_display = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
        st.w_year, st.w_month, st.w_day, st.w_hour, st.w_minute, st.w_second
    );

    // 1. Draw visual stamp via PDFium and serialize
    let doc = OwnedDoc::from_bytes(api, clean_pdf_bytes.to_vec(), None)?;
    let pdf_box = draw_visual_signature_stamp(
        api,
        &doc,
        req.page_index,
        req.rect,
        &signer_label,
        &req.reason,
        &req.location,
        &utc_display,
        req.stamp_png_bytes.as_deref(),
    )?;
    let stamped_bytes = doc.save_to_bytes()?;
    drop(doc);

    // 2. Embed ISO 32000 /Type /Sig + Widget + /AcroForm via lopdf
    let mut lo_doc = Document::load_mem(&stamped_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;

    let pages_map = lo_doc.get_pages();
    let page_num = (req.page_index + 1) as u32;
    let page_id = *pages_map
        .get(&page_num)
        .ok_or_else(|| PdfError::PageOutOfRange(req.page_index, pages_map.len()))?;

    // Count existing signatures and collect existing field names for a unique field name
    let mut existing_names: HashSet<String> = HashSet::new();
    let mut existing_sig_count = 0usize;
    for obj in lo_doc.objects.values() {
        if let Ok(d) = obj.as_dict() {
            if d.get(b"Type")
                .ok()
                .and_then(|v| v.as_name().ok())
                .map(|n| n == b"Sig")
                .unwrap_or(false)
            {
                existing_sig_count += 1;
            }
            if let Ok(t) = d.get(b"T") {
                let s = decode_pdf_string(t);
                if !s.is_empty() {
                    existing_names.insert(s);
                }
            }
        }
    }
    let mut seq = existing_sig_count + 1;
    let field_name = loop {
        let cand = format!("Signature{seq}");
        if !existing_names.contains(&cand) {
            break cand;
        }
        seq += 1;
    };

    // Build /Type /Sig dictionary
    let mut sig_dict = Dictionary::new();
    sig_dict.set(b"Type", Object::Name(b"Sig".to_vec()));
    sig_dict.set(b"Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
    sig_dict.set(b"SubFilter", Object::Name(b"adbe.pkcs7.detached".to_vec()));
    sig_dict.set(b"Name", encode_pdf_string(&signer_label));
    sig_dict.set(b"M", Object::String(pdf_date.into_bytes(), StringFormat::Literal));
    if !req.reason.trim().is_empty() {
        sig_dict.set(b"Reason", encode_pdf_string(req.reason.trim()));
    }
    if !req.location.trim().is_empty() {
        sig_dict.set(b"Location", encode_pdf_string(req.location.trim()));
    }
    sig_dict.set(
        b"ByteRange",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
        ]),
    );
    sig_dict.set(
        b"Contents",
        Object::String(vec![0u8; SIG_CONTENTS_BYTES], StringFormat::Hexadecimal),
    );
    let sig_id = lo_doc.add_object(sig_dict);

    // Build Signature Widget annotation
    let mut widget_dict = Dictionary::new();
    widget_dict.set(b"Type", Object::Name(b"Annot".to_vec()));
    widget_dict.set(b"Subtype", Object::Name(b"Widget".to_vec()));
    widget_dict.set(b"FT", Object::Name(b"Sig".to_vec()));
    widget_dict.set(b"T", encode_pdf_string(&field_name));
    widget_dict.set(b"V", Object::Reference(sig_id));
    widget_dict.set(b"P", Object::Reference(page_id));
    widget_dict.set(
        b"Rect",
        Object::Array(vec![
            Object::Real(pdf_box[0]),
            Object::Real(pdf_box[1]),
            Object::Real(pdf_box[2]),
            Object::Real(pdf_box[3]),
        ]),
    );
    widget_dict.set(b"F", Object::Integer(132));
    let widget_id = lo_doc.add_object(widget_dict);

    // Attach widget to page's /Annots
    let existing_annots = lo_doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| d.get(b"Annots").ok())
        .cloned();
    match existing_annots {
        Some(Object::Reference(annots_ref)) => {
            if let Ok(Object::Array(arr)) = lo_doc.get_object_mut(annots_ref) {
                arr.push(Object::Reference(widget_id));
            }
        }
        Some(Object::Array(mut arr)) => {
            arr.push(Object::Reference(widget_id));
            if let Ok(page_dict) = lo_doc.get_dictionary_mut(page_id) {
                page_dict.set(b"Annots", Object::Array(arr));
            }
        }
        _ => {
            if let Ok(page_dict) = lo_doc.get_dictionary_mut(page_id) {
                page_dict.set(b"Annots", Object::Array(vec![Object::Reference(widget_id)]));
            }
        }
    }

    // Attach widget to Catalog's /AcroForm
    let root_id = lo_doc
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .map_err(|e| PdfError::Other(format!("Missing /Root in trailer: {e}")))?;

    let existing_acro = lo_doc
        .get_dictionary(root_id)
        .ok()
        .and_then(|d| d.get(b"AcroForm").ok())
        .cloned();

    match existing_acro {
        Some(Object::Reference(acro_id)) => {
            let existing_fields_ref = lo_doc
                .get_dictionary(acro_id)
                .ok()
                .and_then(|d| d.get(b"Fields").ok())
                .and_then(|o| o.as_reference().ok());
            if let Some(fields_id) = existing_fields_ref {
                let appended = if let Ok(Object::Array(fields)) = lo_doc.get_object_mut(fields_id) {
                    fields.push(Object::Reference(widget_id));
                    true
                } else {
                    false
                };
                if let Ok(acro_dict) = lo_doc.get_dictionary_mut(acro_id) {
                    acro_dict.set(b"SigFlags", Object::Integer(3));
                    if !appended {
                        acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)]));
                    }
                }
            } else if let Ok(acro_dict) = lo_doc.get_dictionary_mut(acro_id) {
                acro_dict.set(b"SigFlags", Object::Integer(3));
                match acro_dict.get_mut(b"Fields") {
                    Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                    _ => acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)])),
                }
            }
        }
        Some(Object::Dictionary(mut acro_dict)) => {
            acro_dict.set(b"SigFlags", Object::Integer(3));
            let existing_fields_ref = acro_dict
                .get(b"Fields")
                .ok()
                .and_then(|o| o.as_reference().ok());
            if let Some(fields_id) = existing_fields_ref {
                let appended = if let Ok(Object::Array(fields)) = lo_doc.get_object_mut(fields_id) {
                    fields.push(Object::Reference(widget_id));
                    true
                } else {
                    false
                };
                if !appended {
                    acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)]));
                }
            } else {
                match acro_dict.get_mut(b"Fields") {
                    Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                    _ => acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)])),
                }
            }
            if let Ok(root_dict) = lo_doc.get_dictionary_mut(root_id) {
                root_dict.set(b"AcroForm", Object::Dictionary(acro_dict));
            }
        }
        _ => {
            let mut acro_dict = Dictionary::new();
            acro_dict.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)]));
            acro_dict.set(b"SigFlags", Object::Integer(3));
            let acro_id = lo_doc.add_object(acro_dict);
            if let Ok(root_dict) = lo_doc.get_dictionary_mut(root_id) {
                root_dict.set(b"AcroForm", Object::Reference(acro_id));
            }
        }
    }

    // Re-apply original encryption before saving and signing: lopdf keeps `/Contents` of
    // `/Type /Sig` unencrypted per ISO 32000-1 §7.6.2 while encrypting all other strings/streams.
    if let Some(prot) = protection {
        crate::security::apply_protection_file_id(&mut lo_doc, prot);
        if crate::security::parse_pdf_version(&prot.pdf_version)
            > crate::security::parse_pdf_version(&lo_doc.version)
        {
            lo_doc.version = prot.pdf_version.clone();
        }
        let enc_ver = prot.state.version();
        if enc_ver == 4 && crate::security::parse_pdf_version(&lo_doc.version) < (1, 6) {
            lo_doc.version = "1.6".to_string();
        } else if enc_ver >= 5 && crate::security::parse_pdf_version(&lo_doc.version) < (2, 0) {
            lo_doc.version = "2.0".to_string();
        }
        lo_doc
            .encrypt(&prot.state)
            .map_err(|e| PdfError::Other(format!("Failed to preserve encryption while signing: {e}")))?;
        crate::security::fixup_encrypted_dict_after_lopdf(&mut lo_doc);
    }

    let mut pdf_bytes = Vec::with_capacity(stamped_bytes.len() + SIG_CONTENTS_BYTES * 2 + 4096);
    lo_doc
        .save_to(&mut pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed: {e}")))?;

    // 3. Locate placeholder /Contents <0000...> and /ByteRange [0 1000000000 ...] strictly in `sig_id`
    let hex_len = SIG_CONTENTS_BYTES * 2;
    let mut contents_needle = Vec::with_capacity(hex_len + 2);
    contents_needle.push(b'<');
    contents_needle.resize(hex_len + 1, b'0');
    contents_needle.push(b'>');
    let br_needle = BYTE_RANGE_PLACEHOLDER.as_bytes();

    let (contents_start, br_pos) =
        locate_sig_dict_placeholders(&pdf_bytes, sig_id, 0, &contents_needle, br_needle)?;
    let contents_end = contents_start + contents_needle.len();

    let r1_len = contents_start;
    let r2_off = contents_end;
    let r2_len = pdf_bytes.len() - contents_end;
    let mut br_real = format!("[0 {} {} {}]", r1_len, r2_off, r2_len);
    if br_real.len() > br_needle.len() {
        return Err(PdfError::Other("Formatted ByteRange exceeds placeholder".into()));
    }
    while br_real.len() < br_needle.len() {
        br_real.push(' ');
    }
    pdf_bytes[br_pos..br_pos + br_needle.len()].copy_from_slice(br_real.as_bytes());

    // 4. Sign the exact ByteRange slices with CryptSignMessage (detached SHA-256 CMS)
    let der = win_crypto::sign_detached_pkcs7(
        &cert,
        &pdf_bytes[0..contents_start],
        &pdf_bytes[contents_end..],
    )?;
    if der.len() > SIG_CONTENTS_BYTES {
        return Err(PdfError::Other(format!(
            "PKCS#7 signature ({} bytes) exceeds reserved {} bytes",
            der.len(),
            SIG_CONTENTS_BYTES
        )));
    }

    // 5. Patch DER hex into <...>
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let hex_dst = &mut pdf_bytes[contents_start + 1..contents_start + 1 + der.len() * 2];
    for (i, &byte) in der.iter().enumerate() {
        hex_dst[i * 2] = HEX[(byte >> 4) as usize];
        hex_dst[i * 2 + 1] = HEX[(byte & 0x0F) as usize];
    }

    // 6. Sanity check that PDFium can load the signed PDF
    let open_pw = if protection.is_some() {
        verify_password
    } else {
        None
    };
    let _verify_open = OwnedDoc::from_bytes(api, pdf_bytes.clone(), open_pw)?;
    Ok(pdf_bytes)
}

/// Format PDF date string like `D:20261210003101+07'00'` -> `2026-12-10 00:31:01 +07:00`.
pub fn format_pdf_date(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let s = trimmed.strip_prefix("D:").unwrap_or(trimmed);
    let bytes = s.as_bytes();
    if bytes.len() < 8 || !bytes[..8].iter().all(|b| b.is_ascii_digit()) {
        return trimmed.to_string();
    }
    let year = &s[0..4];
    let month = &s[4..6];
    let day = &s[6..8];
    let mut out = format!("{}-{}-{}", year, month, day);
    if bytes.len() >= 12 && bytes[8..12].iter().all(|b| b.is_ascii_digit()) {
        let hh = &s[8..10];
        let mm = &s[10..12];
        let ss = if bytes.len() >= 14 && bytes[12..14].iter().all(|b| b.is_ascii_digit()) {
            &s[12..14]
        } else {
            "00"
        };
        out.push_str(&format!(" {}:{}:{}", hh, mm, ss));
        let rest_idx = if bytes.len() >= 14 && bytes[12..14].iter().all(|b| b.is_ascii_digit()) {
            14
        } else {
            12
        };
        let rest = s[rest_idx..].trim();
        if rest.starts_with('Z') || rest.starts_with('z') {
            out.push_str(" UTC");
        } else if (rest.starts_with('+') || rest.starts_with('-')) && rest.len() >= 3 {
            let sign = &rest[0..1];
            let tz_clean: String = rest[1..].chars().filter(|c| c.is_ascii_digit()).collect();
            if tz_clean.len() >= 4 {
                out.push_str(&format!(" {}{}:{}", sign, &tz_clean[0..2], &tz_clean[2..4]));
            } else if tz_clean.len() >= 2 {
                out.push_str(&format!(" {}{}:00", sign, &tz_clean[0..2]));
            }
        }
    }
    out
}

/// Minimal ASN.1 DER TLV reader used to extract RFC 3161 TSTInfo MessageImprint.
fn read_der_tlv(data: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    if data.len() < 2 {
        return None;
    }
    let tag = data[0];
    let lb = data[1];
    let (header_len, val_len) = if lb & 0x80 == 0 {
        (2usize, lb as usize)
    } else {
        let n = (lb & 0x7F) as usize;
        if n == 0 || n > 4 || 2 + n > data.len() {
            return None;
        }
        let mut cl = 0usize;
        for &b in &data[2..2 + n] {
            cl = (cl << 8) | (b as usize);
        }
        (2 + n, cl)
    };
    let end = header_len.checked_add(val_len)?;
    if end > data.len() {
        return None;
    }
    Some((tag, &data[header_len..end], &data[end..]))
}

/// Parse RFC 3161 `TSTInfo` SEQUENCE to extract `(hash_alg_name, hashed_message)`.
fn parse_tst_info_imprint(tst_der: &[u8]) -> Option<(&'static str, Vec<u8>)> {
    let (tag, mut body, _) = read_der_tlv(tst_der)?;
    if tag != 0x30 {
        return None;
    }
    // Skip version (INTEGER 0x02) and policy (OID 0x06)
    let (t1, _, r1) = read_der_tlv(body)?;
    if t1 != 0x02 {
        return None;
    }
    let (t2, _, r2) = read_der_tlv(r1)?;
    if t2 != 0x06 {
        return None;
    }
    body = r2;
    // messageImprint: SEQUENCE { hashAlgorithm AlgorithmIdentifier, hashedMessage OCTET STRING }
    let (t3, mi_body, _) = read_der_tlv(body)?;
    if t3 != 0x30 {
        return None;
    }
    let (t_alg, alg_body, mi_rest) = read_der_tlv(mi_body)?;
    if t_alg != 0x30 {
        return None;
    }
    let (t_oid, oid_bytes, _) = read_der_tlv(alg_body)?;
    if t_oid != 0x06 {
        return None;
    }
    let (t_hash, hash_bytes, _) = read_der_tlv(mi_rest)?;
    if t_hash != 0x04 {
        return None;
    }
    // Standard digest OID encodings (DER value bytes)
    let alg_name: &'static str = match oid_bytes {
        [0x2B, 0x0E, 0x03, 0x02, 0x1A] => "SHA1",
        [0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01] => "SHA256",
        [0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02] => "SHA384",
        [0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03] => "SHA512",
        _ => return None,
    };
    Some((alg_name, hash_bytes.to_vec()))
}

struct WidgetPlacement {
    field_name: String,
    page_index: usize,
    norm_rect: NormRect,
}

fn collect_signature_widgets(api: &PdfiumApi, doc: &OwnedDoc) -> Vec<WidgetPlacement> {
    let mut out = Vec::new();
    let (Some(get_ft), Some(get_name)) = (
        api.fpdf_annot_get_form_field_type,
        api.fpdf_annot_get_form_field_name,
    ) else {
        return out;
    };
    if doc.form_handle.is_null() {
        return out;
    }
    let page_count = doc.page_count();
    for p_idx in 0..page_count {
        let Ok(page) = OwnedPage::load_with_form(api, doc, p_idx) else {
            continue;
        };
        let geom = page.geometry();
        let count = unsafe { (api.fpdf_page_get_annot_count)(page.page) }.max(0);
        for a_idx in 0..count {
            let annot = unsafe { (api.fpdf_page_get_annot)(page.page, a_idx) };
            if annot.is_null() {
                continue;
            }
            let ft = unsafe { get_ft(doc.form_handle, annot) };
            if ft == FPDF_FORMFIELD_SIGNATURE {
                let mut rect = FsRectF::default();
                let ok_rect = unsafe { (api.fpdf_annot_get_rect)(annot, &mut rect) } != 0;
                let nlen = unsafe { get_name(doc.form_handle, annot, std::ptr::null_mut(), 0) };
                let field_name = if nlen >= 2 {
                    let mut buf = vec![0u16; (nlen as usize + 1) / 2];
                    unsafe { get_name(doc.form_handle, annot, buf.as_mut_ptr(), nlen) };
                    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    String::from_utf16_lossy(&buf[..end])
                } else {
                    String::new()
                };
                if ok_rect {
                    let min_x = rect.left.min(rect.right);
                    let max_x = rect.left.max(rect.right);
                    let min_y = rect.bottom.min(rect.top);
                    let max_y = rect.bottom.max(rect.top);
                    if (max_x - min_x) > 1.0 && (max_y - min_y) > 1.0 {
                        let norm_rect = geom.pdf_rect_to_norm_ui([min_x, min_y, max_x, max_y]);
                        out.push(WidgetPlacement {
                            field_name,
                            page_index: p_idx,
                            norm_rect,
                        });
                    }
                }
            }
            unsafe { (api.fpdf_page_close_annot)(annot) };
        }
    }
    out
}

#[derive(Default)]
struct LopdfSigMeta {
    field_name: String,
    signer_name: String,
    reason: String,
    location: String,
    signing_time: String,
    sub_filter: String,
    byte_range: Option<[usize; 4]>,
    contents: Vec<u8>,
    cert_der: Option<Vec<u8>>,
    doc_mdp_permission: u32,
    is_timestamp: bool,
}

fn resolve_obj<'a>(doc: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    let mut cur = obj;
    for _ in 0..8 {
        match cur {
            Object::Reference(id) => cur = doc.get_object(*id).ok()?,
            other => return Some(other),
        }
    }
    None
}

fn extract_doc_mdp_permission(doc: &Document, sig_dict: &Dictionary) -> u32 {
    let Ok(ref_raw) = sig_dict.get(b"Reference") else {
        return 0;
    };
    let Some(Object::Array(refs)) = resolve_obj(doc, ref_raw) else {
        return 0;
    };
    for item in refs {
        let Some(Object::Dictionary(sig_ref)) = resolve_obj(doc, item) else {
            continue;
        };
        let is_doc_mdp = sig_ref
            .get(b"TransformMethod")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
            .and_then(|o| o.as_name().ok())
            .map(|n| n == b"DocMDP")
            .unwrap_or(false);
        if !is_doc_mdp {
            continue;
        }
        if let Some(Object::Dictionary(tp)) = sig_ref
            .get(b"TransformParams")
            .ok()
            .and_then(|o| resolve_obj(doc, o))
        {
            if let Ok(p) = tp.get(b"P").and_then(|o| o.as_i64()) {
                if (1..=3).contains(&p) {
                    return p as u32;
                }
            }
        }
        return 2;
    }
    0
}

fn extract_lopdf_cert_der(doc: &Document, dict: &Dictionary) -> Option<Vec<u8>> {
    let obj = dict.get(b"Cert").ok()?;
    let resolved = match obj {
        Object::Reference(id) => doc.get_object(*id).ok()?,
        other => other,
    };
    match resolved {
        Object::String(bytes, _) => Some(bytes.clone()),
        Object::Array(arr) => {
            for item in arr {
                let r = match item {
                    Object::Reference(id) => doc.get_object(*id).ok(),
                    other => Some(other),
                };
                if let Some(Object::String(bytes, _)) = r {
                    if !bytes.is_empty() {
                        return Some(bytes.clone());
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn load_lopdf_for_verify(pdf_bytes: &[u8], password: Option<&str>) -> Option<Document> {
    if let Some(pw) = password {
        if let Ok(doc) = crate::security::load_lopdf_decrypted(pdf_bytes, pw) {
            if !doc.is_encrypted() {
                return Some(doc);
            }
        }
    }
    if let Ok(doc) = Document::load_mem(pdf_bytes) {
        if !doc.is_encrypted() {
            return Some(doc);
        }
    }
    if let Ok(doc) = crate::security::load_lopdf_decrypted(pdf_bytes, "") {
        if !doc.is_encrypted() {
            return Some(doc);
        }
    }
    None
}

fn collect_lopdf_sig_metas(pdf_bytes: &[u8], password: Option<&str>) -> Vec<LopdfSigMeta> {
    let Some(lo_doc) = load_lopdf_for_verify(pdf_bytes, password) else {
        return Vec::new();
    };
    let mut field_names: HashMap<(u32, u16), String> = HashMap::new();
    for obj in lo_doc.objects.values() {
        if let Ok(dict) = obj.as_dict() {
            if let Ok(Object::Reference(v_id)) = dict.get(b"V") {
                if let Ok(t_obj) = dict.get(b"T") {
                    let name = decode_pdf_string(t_obj);
                    if !name.is_empty() {
                        field_names.insert(*v_id, name);
                    }
                }
            }
        }
    }

    let mut sig_ids: Vec<(u32, u16)> = lo_doc
        .objects
        .iter()
        .filter_map(|(&id, obj)| {
            let dict = obj.as_dict().ok()?;
            let is_sig_type = dict
                .get(b"Type")
                .ok()
                .and_then(|v| v.as_name().ok())
                .map(|n| n == b"Sig" || n == b"DocTimeStamp")
                .unwrap_or(false);
            let has_br_and_contents =
                dict.get(b"ByteRange").is_ok() && dict.get(b"Contents").is_ok();
            if is_sig_type || has_br_and_contents {
                Some(id)
            } else {
                None
            }
        })
        .collect();
    sig_ids.sort();

    let mut out = Vec::new();
    for sig_id in sig_ids {
        let Ok(dict) = lo_doc.get_dictionary(sig_id) else {
            continue;
        };
        let is_timestamp = dict
            .get(b"Type")
            .ok()
            .and_then(|v| v.as_name().ok())
            .map(|n| n == b"DocTimeStamp")
            .unwrap_or(false);
        let sub_filter = dict
            .get(b"SubFilter")
            .ok()
            .map(decode_pdf_string)
            .unwrap_or_default();
        let byte_range = dict
            .get(b"ByteRange")
            .ok()
            .and_then(|o| o.as_array().ok())
            .and_then(|arr| {
                if arr.len() != 4 {
                    return None;
                }
                let a = arr[0].as_i64().ok()?;
                let b = arr[1].as_i64().ok()?;
                let c = arr[2].as_i64().ok()?;
                let d = arr[3].as_i64().ok()?;
                if a < 0 || b < 0 || c < 0 || d < 0 {
                    return None;
                }
                Some([a as usize, b as usize, c as usize, d as usize])
            });
        let contents = dict
            .get(b"Contents")
            .ok()
            .and_then(|o| match o {
                Object::String(b, _) => Some(b.clone()),
                _ => None,
            })
            .unwrap_or_default();
        out.push(LopdfSigMeta {
            field_name: field_names.get(&sig_id).cloned().unwrap_or_default(),
            signer_name: dict.get(b"Name").ok().map(decode_pdf_string).unwrap_or_default(),
            reason: dict.get(b"Reason").ok().map(decode_pdf_string).unwrap_or_default(),
            location: dict
                .get(b"Location")
                .ok()
                .map(decode_pdf_string)
                .unwrap_or_default(),
            signing_time: dict.get(b"M").ok().map(decode_pdf_string).unwrap_or_default(),
            sub_filter: sub_filter.clone(),
            byte_range,
            contents,
            cert_der: extract_lopdf_cert_der(&lo_doc, dict),
            doc_mdp_permission: extract_doc_mdp_permission(&lo_doc, dict),
            is_timestamp: is_timestamp || sub_filter.eq_ignore_ascii_case("ETSI.RFC3161"),
        });
    }
    out
}

struct RawSignatureEntry {
    field_name: String,
    signer_name: String,
    reason: String,
    location: String,
    signing_time: String,
    sub_filter: String,
    byte_range: Option<[usize; 4]>,
    contents: Vec<u8>,
    cert_der: Option<Vec<u8>>,
    doc_mdp_permission: u32,
    is_timestamp: bool,
}

fn collect_pdfium_signatures(api: &PdfiumApi, doc: &OwnedDoc) -> Vec<RawSignatureEntry> {
    let (Some(get_count), Some(get_obj)) =
        (api.fpdf_get_signature_count, api.fpdf_get_signature_object)
    else {
        return Vec::new();
    };
    let count = unsafe { get_count(doc.doc) }.max(0);
    let mut out = Vec::with_capacity(count as usize);

    for i in 0..count {
        let sig = unsafe { get_obj(doc.doc, i) };
        if sig.is_null() {
            continue;
        }
        let byte_range = api.fpdf_signature_obj_get_byte_range.and_then(|f| {
            let n = unsafe { f(sig, std::ptr::null_mut(), 0) };
            if n != 4 {
                return None;
            }
            let mut arr = [0 as c_int; 4];
            unsafe { f(sig, arr.as_mut_ptr(), 4) };
            if arr.iter().any(|&v| v < 0) {
                return None;
            }
            Some([
                arr[0] as usize,
                arr[1] as usize,
                arr[2] as usize,
                arr[3] as usize,
            ])
        });

        let contents = api
            .fpdf_signature_obj_get_contents
            .map(|f| {
                let n = unsafe { f(sig, std::ptr::null_mut(), 0) } as usize;
                if n == 0 {
                    return Vec::new();
                }
                let mut buf = vec![0u8; n];
                unsafe { f(sig, buf.as_mut_ptr() as *mut c_void, n as c_ulong) };
                buf
            })
            .unwrap_or_default();

        let sub_filter = api
            .fpdf_signature_obj_get_sub_filter
            .map(|f| {
                let n = unsafe { f(sig, std::ptr::null_mut(), 0) } as usize;
                if n == 0 {
                    return String::new();
                }
                let mut buf = vec![0u8; n];
                unsafe { f(sig, buf.as_mut_ptr() as *mut c_char, n as c_ulong) };
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..end]).to_string()
            })
            .unwrap_or_default();

        let reason = api
            .fpdf_signature_obj_get_reason
            .map(|f| {
                let n = unsafe { f(sig, std::ptr::null_mut(), 0) } as usize;
                if n < 2 {
                    return String::new();
                }
                let mut buf = vec![0u16; (n + 1) / 2];
                unsafe { f(sig, buf.as_mut_ptr() as *mut c_void, n as c_ulong) };
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                String::from_utf16_lossy(&buf[..end])
            })
            .unwrap_or_default();

        let signing_time = api
            .fpdf_signature_obj_get_time
            .map(|f| {
                let n = unsafe { f(sig, std::ptr::null_mut(), 0) } as usize;
                if n == 0 {
                    return String::new();
                }
                let mut buf = vec![0u8; n];
                unsafe { f(sig, buf.as_mut_ptr() as *mut c_char, n as c_ulong) };
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..end]).to_string()
            })
            .unwrap_or_default();

        let doc_mdp_permission = api
            .fpdf_signature_obj_get_doc_mdp_permission
            .map(|f| unsafe { f(sig) } as u32)
            .unwrap_or(0);

        let is_timestamp = sub_filter.eq_ignore_ascii_case("ETSI.RFC3161");

        out.push(RawSignatureEntry {
            field_name: String::new(),
            signer_name: String::new(),
            reason,
            location: String::new(),
            signing_time,
            sub_filter,
            byte_range,
            contents,
            cert_der: None,
            doc_mdp_permission,
            is_timestamp,
        });
    }
    out
}

pub fn verify_pdf_signatures_with_doc(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pdf_bytes: &[u8],
) -> PdfResult<Vec<PdfSignatureStatus>> {
    verify_pdf_signatures_with_doc_pw(api, doc, pdf_bytes, None)
}

pub fn verify_pdf_signatures_with_doc_pw(
    api: &PdfiumApi,
    doc: &OwnedDoc,
    pdf_bytes: &[u8],
    password: Option<&str>,
) -> PdfResult<Vec<PdfSignatureStatus>> {
    let widgets = collect_signature_widgets(api, doc);
    let mut lopdf_metas = collect_lopdf_sig_metas(pdf_bytes, password);
    let mut entries = collect_pdfium_signatures(api, doc);

    // Enrich PDFium entries with lopdf metadata (/T, /Name, /Location, /Cert)
    for entry in &mut entries {
        let matched_idx = entry
            .byte_range
            .and_then(|br| lopdf_metas.iter().position(|m| m.byte_range == Some(br)))
            .or_else(|| {
                if !entry.contents.is_empty() {
                    let prefix = &entry.contents[..entry.contents.len().min(32)];
                    lopdf_metas
                        .iter()
                        .position(|m| m.contents.len() >= prefix.len() && &m.contents[..prefix.len()] == prefix)
                } else {
                    None
                }
            });
        if let Some(mi) = matched_idx {
            let meta = lopdf_metas.remove(mi);
            if entry.field_name.is_empty() {
                entry.field_name = meta.field_name;
            }
            if entry.signer_name.is_empty() {
                entry.signer_name = meta.signer_name;
            }
            if entry.reason.is_empty() {
                entry.reason = meta.reason;
            }
            if entry.location.is_empty() {
                entry.location = meta.location;
            }
            if entry.signing_time.is_empty() {
                entry.signing_time = meta.signing_time;
            }
            if entry.sub_filter.is_empty() {
                entry.sub_filter = meta.sub_filter;
            }
            if entry.cert_der.is_none() {
                entry.cert_der = meta.cert_der;
            }
            if entry.doc_mdp_permission == 0 {
                entry.doc_mdp_permission = meta.doc_mdp_permission;
            }
            entry.is_timestamp = entry.is_timestamp || meta.is_timestamp;
        }
    }

    // Append any remaining lopdf signatures not enumerated by PDFium (e.g., unusual DocTimeStamp)
    for meta in lopdf_metas {
        entries.push(RawSignatureEntry {
            field_name: meta.field_name,
            signer_name: meta.signer_name,
            reason: meta.reason,
            location: meta.location,
            signing_time: meta.signing_time,
            sub_filter: meta.sub_filter,
            byte_range: meta.byte_range,
            contents: meta.contents,
            cert_der: meta.cert_der,
            doc_mdp_permission: meta.doc_mdp_permission,
            is_timestamp: meta.is_timestamp,
        });
    }

    struct VerifiedSigEntry {
        status: PdfSignatureStatus,
        byte_range_end: Option<usize>,
    }

    let mut verified: Vec<VerifiedSigEntry> = Vec::with_capacity(entries.len());
    for (idx, entry) in entries.into_iter().enumerate() {
        let field_name = if !entry.field_name.is_empty() {
            entry.field_name
        } else if let Some(w) = widgets.get(idx) {
            if !w.field_name.is_empty() {
                w.field_name.clone()
            } else {
                format!("Signature{}", idx + 1)
            }
        } else {
            format!("Signature{}", idx + 1)
        };

        let matched_widget = widgets
            .iter()
            .find(|w| !w.field_name.is_empty() && w.field_name == field_name)
            .or_else(|| widgets.get(idx));
        let page_index = matched_widget.map(|w| w.page_index);
        let norm_rect = matched_widget.map(|w| w.norm_rect);

        let sf_lower = entry.sub_filter.to_ascii_lowercase();
        let is_x509 = sf_lower == "adbe.x509.rsa_sha1";
        let is_pkcs7_sha1 = sf_lower == "adbe.pkcs7.sha1";
        let is_rfc3161 = sf_lower == "etsi.rfc3161" || entry.is_timestamp;
        let is_detached_cms =
            sf_lower.is_empty() || sf_lower == "adbe.pkcs7.detached" || sf_lower == "etsi.cades.detached";

        let der = exact_der_slice(&entry.contents);

        // Validate ByteRange (supports both full-doc and incremental/multi-signed PDFs)
        let (byte_range_valid, covers_whole_document, part1_opt, part2_opt) =
            if let Some([o1, l1, o2, l2]) = entry.byte_range {
                let end = o2.saturating_add(l2);
                let in_bounds = o1 == 0 && l1 > 0 && o2 > l1 && end <= pdf_bytes.len();
                if in_bounds {
                    let gap = &pdf_bytes[l1..o2];
                    let gap_valid = contents_gap_matches(gap, &entry.contents);
                    let whole_doc =
                        gap_valid && pdf_bytes[end..].iter().all(|b| b.is_ascii_whitespace());
                    if gap_valid {
                        (
                            true,
                            whole_doc,
                            Some(&pdf_bytes[o1..o1 + l1]),
                            Some(&pdf_bytes[o2..end]),
                        )
                    } else {
                        (false, false, None, None)
                    }
                } else {
                    (false, false, None, None)
                }
            } else {
                (false, false, None, None)
            };

        let mut unsupported = false;
        let (crypto_valid, cert_meta) = if let (Some(p1), Some(p2)) = (part1_opt, part2_opt) {
            if is_detached_cms {
                win_crypto::verify_detached_pkcs7(der, p1, p2)
            } else if is_pkcs7_sha1 {
                let (cms_ok, decoded_opt, meta) = win_crypto::verify_attached_cms(der);
                let digest_ok = if cms_ok {
                    if let (Some(decoded), Some(sha1)) =
                        (decoded_opt, win_crypto::compute_hash("SHA1", &[p1, p2]))
                    {
                        if decoded == sha1 {
                            true
                        } else if let Some((0x04, inner, _)) = read_der_tlv(&decoded) {
                            inner == sha1.as_slice()
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                (cms_ok && digest_ok, meta)
            } else if is_rfc3161 {
                let (cms_ok, decoded_opt, meta) = win_crypto::verify_attached_cms(der);
                let digest_ok = if cms_ok {
                    if let Some(tst_der) = decoded_opt {
                        if let Some((alg, expected_hash)) = parse_tst_info_imprint(&tst_der) {
                            win_crypto::compute_hash(alg, &[p1, p2])
                                .map(|actual| actual == expected_hash)
                                .unwrap_or(false)
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                (cms_ok && digest_ok, meta)
            } else if is_x509 {
                let cert_bytes = entry.cert_der.as_deref().unwrap_or(&[]);
                win_crypto::verify_x509_rsa_sha1(&entry.contents, cert_bytes, p1, p2)
            } else {
                unsupported = true;
                (false, win_crypto::inspect_cms_signer_cert(der))
            }
        } else {
            // ByteRange broken/modified — STILL inspect embedded certificate so UI shows Signer & CA!
            let meta = if is_x509 {
                entry
                    .cert_der
                    .as_deref()
                    .and_then(win_crypto::inspect_x509_cert)
            } else {
                win_crypto::inspect_cms_signer_cert(der)
            };
            (false, meta)
        };

        let mut signer_cn = entry.signer_name;
        let mut issuer_cn = String::new();
        let mut cert_valid_from = String::new();
        let mut cert_valid_to = String::new();
        let mut chain_trusted = false;
        if let Some(cm) = cert_meta {
            if !cm.signer_cn.is_empty() {
                signer_cn = cm.signer_cn;
            }
            issuer_cn = cm.issuer_cn;
            cert_valid_from = cm.valid_from;
            cert_valid_to = cm.valid_to;
            chain_trusted = cm.chain_trusted;
        }

        let (trust_status, status_detail) = if !byte_range_valid {
            ("invalid".to_string(), "invalid_byte_range".to_string())
        } else if !crypto_valid {
            (
                "invalid".to_string(),
                if unsupported {
                    "unsupported_subfilter".to_string()
                } else {
                    "invalid_crypto".to_string()
                },
            )
        } else if chain_trusted {
            (
                "trusted".to_string(),
                if covers_whole_document {
                    "valid_trusted".to_string()
                } else {
                    "valid_partial_revision".to_string()
                },
            )
        } else {
            (
                "untrusted".to_string(),
                if covers_whole_document {
                    "valid_untrusted".to_string()
                } else {
                    "valid_partial_revision".to_string()
                },
            )
        };

        let signed_revision_end = if byte_range_valid && !covers_whole_document {
            entry.byte_range.map(|[_, _, o2, l2]| o2.saturating_add(l2))
        } else {
            None
        };
        let byte_range_end = if byte_range_valid {
            entry.byte_range.map(|[_, _, o2, l2]| o2.saturating_add(l2))
        } else {
            None
        };

        verified.push(VerifiedSigEntry {
            byte_range_end,
            status: PdfSignatureStatus {
                field_name,
                signer_cn,
                issuer_cn,
                cert_valid_from,
                cert_valid_to,
                reason: entry.reason,
                location: entry.location,
                signing_time: format_pdf_date(&entry.signing_time),
                byte_range_valid,
                crypto_valid,
                covers_whole_document,
                trust_status,
                status_detail,
                doc_mdp_permission: entry.doc_mdp_permission,
                is_timestamp: is_rfc3161,
                page_index,
                norm_rect,
                signed_revision_end,
                subsequent_changes: "none".to_string(),
                sub_filter: entry.sub_filter,
            },
        });
    }

    // Order chronologically by covered revision byte end
    verified.sort_by_key(|v| v.byte_range_end.unwrap_or(usize::MAX));

    // Evaluate ISO 32000-1 / DocMDP incremental revision diffs for non-final revisions
    let last_valid = verified
        .iter()
        .enumerate()
        .rev()
        .find(|(_, v)| v.status.byte_range_valid && v.status.crypto_valid)
        .map(|(i, v)| {
            (
                i,
                v.byte_range_end.unwrap_or(pdf_bytes.len()),
                v.status.covers_whole_document,
            )
        });

    if let Some((_, last_valid_end, last_covers_whole_doc)) = last_valid {
        let full_doc = load_lopdf_for_verify(pdf_bytes, password);
        let last_sig_doc = if !last_covers_whole_doc && last_valid_end <= pdf_bytes.len() {
            load_lopdf_for_verify(&pdf_bytes[..last_valid_end], password)
        } else {
            None
        };

        for entry in &mut verified {
            if !entry.status.byte_range_valid || !entry.status.crypto_valid {
                entry.status.subsequent_changes = "none".to_string();
                continue;
            }
            if entry.status.covers_whole_document {
                entry.status.subsequent_changes = "none".to_string();
                continue;
            }
            let Some(end_i) = entry.byte_range_end else {
                continue;
            };
            let Some(ref target_doc) = full_doc else {
                entry.status.subsequent_changes = "unsigned_updates".to_string();
                entry.status.status_detail = "valid_partial_revision".to_string();
                continue;
            };

            if last_covers_whole_doc && end_i < last_valid_end {
                match classify_incremental_diff(
                    api,
                    &pdf_bytes[..end_i],
                    target_doc,
                    entry.status.doc_mdp_permission,
                    password,
                ) {
                    DiffVerdict::PermittedForSigning => {
                        entry.status.subsequent_changes = "subsequent_signatures".to_string();
                        entry.status.status_detail = "valid_subsequent_signatures".to_string();
                    }
                    DiffVerdict::Unverifiable => {
                        entry.status.subsequent_changes = "unsigned_updates".to_string();
                        entry.status.status_detail = "valid_partial_revision".to_string();
                    }
                    DiffVerdict::ContentModified => {
                        entry.status.subsequent_changes = "content_modified".to_string();
                        entry.status.status_detail = "valid_content_modified".to_string();
                    }
                }
            } else {
                let _ = &last_sig_doc;
                match classify_incremental_diff(
                    api,
                    &pdf_bytes[..end_i],
                    target_doc,
                    entry.status.doc_mdp_permission,
                    password,
                ) {
                    DiffVerdict::ContentModified => {
                        entry.status.subsequent_changes = "content_modified".to_string();
                        entry.status.status_detail = "valid_content_modified".to_string();
                    }
                    DiffVerdict::PermittedForSigning | DiffVerdict::Unverifiable => {
                        entry.status.subsequent_changes = "unsigned_updates".to_string();
                        entry.status.status_detail = "valid_partial_revision".to_string();
                    }
                }
            }
        }
    }

    Ok(verified.into_iter().map(|v| v.status).collect())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffVerdict {
    PermittedForSigning,
    Unverifiable,
    ContentModified,
}

fn canonical_obj_hash(doc: &Document, obj: &Object) -> [u8; 32] {
    fn feed(
        hasher: &mut Sha256,
        doc: &Document,
        obj: &Object,
        depth: usize,
        ancestors: &mut HashSet<ObjectId>,
    ) {
        if depth > 12 {
            hasher.update(b"D!");
            return;
        }
        match obj {
            Object::Reference(id) => {
                if !ancestors.insert(*id) {
                    hasher.update(b"C!");
                    return;
                }
                match doc.get_object(*id) {
                    Ok(target) => feed(hasher, doc, target, depth + 1, ancestors),
                    Err(_) => hasher.update(b"M!"),
                }
                ancestors.remove(id);
            }
            Object::Null => hasher.update(b"N"),
            Object::Boolean(b) => {
                hasher.update(b"B");
                hasher.update([*b as u8]);
            }
            Object::Integer(i) => {
                hasher.update(b"I");
                hasher.update(i.to_le_bytes());
            }
            Object::Real(r) => {
                hasher.update(b"R");
                // Normalize signed zero and minor float formatting variance
                let v = if *r == 0.0 { 0.0f64 } else { *r as f64 };
                hasher.update(format!("{:.4}", v).as_bytes());
            }
            Object::Name(n) => {
                hasher.update(b"K");
                hasher.update((n.len() as u32).to_le_bytes());
                hasher.update(n);
            }
            Object::String(bytes, _) => {
                hasher.update(b"S");
                hasher.update((bytes.len() as u32).to_le_bytes());
                hasher.update(bytes);
            }
            Object::Array(arr) => {
                hasher.update(b"A");
                hasher.update((arr.len() as u32).to_le_bytes());
                for item in arr {
                    feed(hasher, doc, item, depth + 1, ancestors);
                }
            }
            Object::Dictionary(dict) => {
                let dict_type = dict.get(b"Type").ok().and_then(|o| o.as_name().ok());
                if dict_type == Some(b"Catalog") {
                    hasher.update(b"CAT");
                    return;
                }
                if dict_type == Some(b"Page") {
                    hasher.update(b"PAGE");
                    return;
                }
                let is_sig_ref = dict_type == Some(b"SigRef");
                hasher.update(b"D");
                let mut sorted: BTreeMap<&[u8], &Object> = BTreeMap::new();
                for (k, v) in dict.iter() {
                    let ks = k.as_slice();
                    if ks == b"Parent" || ks == b"P" || (is_sig_ref && ks == b"Data") {
                        continue;
                    }
                    sorted.insert(ks, v);
                }
                hasher.update((sorted.len() as u32).to_le_bytes());
                for (k, v) in sorted {
                    hasher.update((k.len() as u32).to_le_bytes());
                    hasher.update(k);
                    feed(hasher, doc, v, depth + 1, ancestors);
                }
            }
            Object::Stream(stream) => {
                hasher.update(b"T");
                let mut sorted: BTreeMap<&[u8], &Object> = BTreeMap::new();
                for (k, v) in stream.dict.iter() {
                    if k.as_slice() == b"Parent"
                        || k.as_slice() == b"P"
                        || k.as_slice() == b"Length"
                    {
                        continue;
                    }
                    sorted.insert(k.as_slice(), v);
                }
                hasher.update((sorted.len() as u32).to_le_bytes());
                for (k, v) in sorted {
                    hasher.update((k.len() as u32).to_le_bytes());
                    hasher.update(k);
                    feed(hasher, doc, v, depth + 1, ancestors);
                }
                let raw = stream
                    .decompressed_content()
                    .unwrap_or_else(|_| stream.content.clone());
                hasher.update((raw.len() as u64).to_le_bytes());
                hasher.update(&raw);
            }
        }
    }

    let mut hasher = Sha256::new();
    let mut ancestors = HashSet::new();
    feed(&mut hasher, doc, obj, 0, &mut ancestors);
    let out = hasher.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

fn resolve_page_attr(doc: &Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let mut cur_id = page_id;
    for _ in 0..12 {
        let dict = doc.get_dictionary(cur_id).ok()?;
        if let Ok(val) = dict.get(key) {
            return resolve_obj(doc, val).cloned().or_else(|| Some(val.clone()));
        }
        let parent_ref = dict.get(b"Parent").ok()?.as_reference().ok()?;
        cur_id = parent_ref;
    }
    None
}

fn resolve_page_direct_attr(doc: &Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let dict = doc.get_dictionary(page_id).ok()?;
    let val = dict.get(key).ok()?;
    resolve_obj(doc, val).cloned().or_else(|| Some(val.clone()))
}

fn resolve_page_resources_subdicts(
    doc: &Document,
    page_id: ObjectId,
) -> HashMap<Vec<u8>, HashMap<Vec<u8>, Object>> {
    const SUBDICTS: &[&[u8]] = &[
        b"Font",
        b"XObject",
        b"ExtGState",
        b"ColorSpace",
        b"Pattern",
        b"Shading",
        b"Properties",
    ];
    // ISO 32000-1 §7.7.3.4: a page's effective /Resources is the dictionary directly on the
    // page, or if absent, the nearest ancestor /Pages node's /Resources (no merging across levels).
    let mut cur = page_id;
    let mut effective_res: Option<&Dictionary> = None;
    for _ in 0..12 {
        let Ok(dict) = doc.get_dictionary(cur) else {
            break;
        };
        if let Ok(res_raw) = dict.get(b"Resources") {
            if let Some(Object::Dictionary(res_dict)) = resolve_obj(doc, res_raw) {
                effective_res = Some(res_dict);
            }
            break;
        }
        let Ok(Object::Reference(pid)) = dict.get(b"Parent") else {
            break;
        };
        cur = *pid;
    }
    let mut result: HashMap<Vec<u8>, HashMap<Vec<u8>, Object>> = HashMap::new();
    let Some(res_dict) = effective_res else {
        return result;
    };
    for &sub_name in SUBDICTS {
        let Ok(sub_raw) = res_dict.get(sub_name) else {
            continue;
        };
        let Some(Object::Dictionary(sub_dict)) = resolve_obj(doc, sub_raw) else {
            continue;
        };
        let bucket = result.entry(sub_name.to_vec()).or_default();
        for (k, v) in sub_dict.iter() {
            bucket.insert(k.clone(), v.clone());
        }
    }
    result
}

fn scan_pdf_names_in_stream(bytes: &[u8], out: &mut HashSet<Vec<u8>>) {
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
            }
            b'(' => {
                i = skip_pdf_literal_string(bytes, i).unwrap_or(bytes.len());
            }
            b'<' if i + 1 < bytes.len() && bytes[i + 1] == b'<' => {
                i += 2;
            }
            b'<' => {
                i = skip_pdf_hex_string(bytes, i).unwrap_or(bytes.len());
            }
            b'/' => {
                if let Some((name, next_i)) = read_pdf_name(bytes, i) {
                    if !name.is_empty() {
                        out.insert(name);
                    }
                    i = next_i;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
}

/// Collects all PDF Name tokens referenced in the page's `/Contents` stream(s) and transitively
/// inside any Form XObjects or Tiling Patterns already in `res_a`. Returns `None` if any content
/// stream could not be decompressed cleanly (callers fail closed).
fn collect_page_used_resource_names(
    doc: &Document,
    page_id: ObjectId,
    res_a: &HashMap<Vec<u8>, HashMap<Vec<u8>, Object>>,
) -> Option<HashSet<Vec<u8>>> {
    let mut names = HashSet::new();
    let page_dict = doc.get_dictionary(page_id).ok()?;
    if let Ok(contents_raw) = page_dict.get(b"Contents") {
        let mut streams: Vec<&lopdf::Stream> = Vec::new();
        match resolve_obj(doc, contents_raw)? {
            Object::Stream(s) => streams.push(s),
            Object::Array(arr) => {
                for item in arr {
                    if let Some(Object::Stream(s)) = resolve_obj(doc, item) {
                        streams.push(s);
                    }
                }
            }
            _ => {}
        }
        for s in streams {
            let decoded = if s.dict.has(b"Filter") {
                s.decompressed_content().ok()?
            } else {
                s.content.clone()
            };
            scan_pdf_names_in_stream(&decoded, &mut names);
        }
    }
    // Also scan Form XObjects and Tiling Patterns present in `res_a` (depth 1..=3)
    fn scan_sub_stream(
        doc: &Document,
        obj: &Object,
        out: &mut HashSet<Vec<u8>>,
        visited: &mut HashSet<ObjectId>,
        depth: usize,
    ) {
        if depth > 3 {
            return;
        }
        if let Object::Reference(id) = obj {
            if !visited.insert(*id) {
                return;
            }
        }
        let Some(Object::Stream(s)) = resolve_obj(doc, obj) else {
            return;
        };
        let is_form = s
            .dict
            .get(b"Subtype")
            .ok()
            .and_then(|o| o.as_name().ok())
            == Some(b"Form");
        let is_tiling = s
            .dict
            .get(b"PatternType")
            .ok()
            .and_then(|o| o.as_i64().ok())
            == Some(1);
        if !is_form && !is_tiling {
            return;
        }
        if let Ok(decoded) = s.decompressed_content() {
            scan_pdf_names_in_stream(&decoded, out);
        } else if !s.dict.has(b"Filter") {
            scan_pdf_names_in_stream(&s.content, out);
        }
        if let Ok(sub_res_raw) = s.dict.get(b"Resources") {
            if let Some(Object::Dictionary(sub_res)) = resolve_obj(doc, sub_res_raw) {
                for key in [b"XObject".as_slice(), b"Pattern".as_slice()] {
                    if let Ok(m_raw) = sub_res.get(key) {
                        if let Some(Object::Dictionary(m)) = resolve_obj(doc, m_raw) {
                            for (_, v) in m.iter() {
                                scan_sub_stream(doc, v, out, visited, depth + 1);
                            }
                        }
                    }
                }
            }
        }
    }
    let mut visited = HashSet::new();
    for key in [b"XObject".as_slice(), b"Pattern".as_slice()] {
        if let Some(map) = res_a.get(key) {
            for v in map.values() {
                scan_sub_stream(doc, v, &mut names, &mut visited, 0);
            }
        }
    }
    Some(names)
}

fn pdf_num_f64(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r as f64),
        _ => None,
    }
}

fn extract_box_area(obj: &Object) -> Option<f64> {
    let arr = obj.as_array().ok()?;
    if arr.len() != 4 {
        return None;
    }
    let x1 = pdf_num_f64(&arr[0])?;
    let y1 = pdf_num_f64(&arr[1])?;
    let x2 = pdf_num_f64(&arr[2])?;
    let y2 = pdf_num_f64(&arr[3])?;
    Some((x2 - x1).abs() * (y2 - y1).abs())
}

fn extract_dict_rect_dims(doc: &Document, dict: &Dictionary) -> Option<(f64, f64)> {
    let rect_raw = dict.get(b"Rect").ok()?;
    let Object::Array(arr) = resolve_obj(doc, rect_raw)? else {
        return None;
    };
    if arr.len() != 4 {
        return None;
    }
    let x1 = pdf_num_f64(&arr[0])?;
    let y1 = pdf_num_f64(&arr[1])?;
    let x2 = pdf_num_f64(&arr[2])?;
    let y2 = pdf_num_f64(&arr[3])?;
    Some(((x2 - x1).abs(), (y2 - y1).abs()))
}

fn ap_entry_has_non_empty_stream(doc: &Document, obj: &Object) -> bool {
    match resolve_obj(doc, obj) {
        Some(Object::Stream(s)) => {
            let content = s
                .decompressed_content()
                .unwrap_or_else(|_| s.content.clone());
            content.iter().any(|b| !is_pdf_ws(*b))
        }
        Some(Object::Dictionary(sub)) => sub
            .iter()
            .any(|(_, v)| ap_entry_has_non_empty_stream(doc, v)),
        _ => false,
    }
}

fn widget_has_visible_appearance(doc: &Document, dict: &Dictionary) -> bool {
    let flags = dict
        .get(b"F")
        .ok()
        .and_then(|o| resolve_obj(doc, o))
        .and_then(|o| o.as_i64().ok())
        .unwrap_or(0);
    // ISO 32000-1 Table 165: bit 2 (0x02) = Hidden (neither displayed nor printed)
    if (flags & 0x02) != 0 {
        return false;
    }
    let Some((rw, rh)) = extract_dict_rect_dims(doc, dict) else {
        return false;
    };
    if rw <= 0.5 || rh <= 0.5 {
        return false;
    }
    if let Ok(ap_raw) = dict.get(b"AP") {
        if let Some(Object::Dictionary(ap_dict)) = resolve_obj(doc, ap_raw) {
            for k in [b"N".as_slice(), b"R".as_slice(), b"D".as_slice()] {
                if let Ok(v) = ap_dict.get(k) {
                    if ap_entry_has_non_empty_stream(doc, v) {
                        return true;
                    }
                }
            }
        }
    }
    if let Ok(mk_raw) = dict.get(b"MK") {
        if let Some(Object::Dictionary(mk)) = resolve_obj(doc, mk_raw) {
            for k in [b"BG".as_slice(), b"BC".as_slice(), b"CA".as_slice(), b"I".as_slice()] {
                if mk.has(k) {
                    return true;
                }
            }
        }
    }
    for k in [b"V".as_slice(), b"DV".as_slice()] {
        if let Ok(v_raw) = dict.get(k) {
            match resolve_obj(doc, v_raw) {
                Some(Object::String(b, _)) if !b.is_empty() => return true,
                Some(Object::Name(n)) if !n.is_empty() && n != b"Off" => return true,
                _ => {}
            }
        }
    }
    false
}

fn extract_dict_rect_box(doc: &Document, dict: &Dictionary) -> Option<[f32; 4]> {
    let raw = dict.get(b"Rect").ok()?;
    let Some(Object::Array(arr)) = resolve_obj(doc, raw) else {
        return None;
    };
    if arr.len() != 4 {
        return None;
    }
    let x1 = pdf_num_f64(&arr[0])? as f32;
    let y1 = pdf_num_f64(&arr[1])? as f32;
    let x2 = pdf_num_f64(&arr[2])? as f32;
    let y2 = pdf_num_f64(&arr[3])? as f32;
    Some([x1.min(x2), y1.min(y2), x1.max(x2), y1.max(y2)])
}

fn widget_rect_overlaps_page_text(
    api: &PdfiumApi,
    rev_a_doc: &OwnedDoc,
    page_idx: usize,
    widget_rect: [f32; 4],
) -> bool {
    let Ok(page) = OwnedPage::load(api, rev_a_doc.doc, page_idx) else {
        return true;
    };
    let text_page = unsafe { (api.fpdf_text_load_page)(page.page) };
    if text_page.is_null() {
        return false;
    }
    let count = unsafe { (api.fpdf_text_count_chars)(text_page) };
    let mut overlaps = false;
    for i in 0..count {
        let ch = unsafe { (api.fpdf_text_get_unicode)(text_page, i) };
        if ch == 0 || char::from_u32(ch).map(|c| c.is_whitespace()).unwrap_or(false) {
            continue;
        }
        let mut r = crate::pdfium_ffi::FsRectF::default();
        let ok = unsafe { (api.fpdf_text_get_loose_char_box)(text_page, i, &mut r) };
        let mut box_pdf = if ok != 0 {
            let min_x = r.left.min(r.right);
            let max_x = r.left.max(r.right);
            let min_y = r.bottom.min(r.top);
            let max_y = r.bottom.max(r.top);
            if max_x - min_x > 0.01 && max_y - min_y > 0.01 {
                Some([min_x, min_y, max_x, max_y])
            } else {
                None
            }
        } else {
            None
        };
        if box_pdf.is_none() {
            if let Some(get_char_box) = api.fpdf_text_get_char_box {
                let (mut l, mut ri, mut b, mut t) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
                if unsafe { get_char_box(text_page, i, &mut l, &mut ri, &mut b, &mut t) } != 0 {
                    let min_x = (l as f32).min(ri as f32);
                    let max_x = (l as f32).max(ri as f32);
                    let min_y = (b as f32).min(t as f32);
                    let max_y = (b as f32).max(t as f32);
                    if max_x - min_x > 0.01 && max_y - min_y > 0.01 {
                        box_pdf = Some([min_x, min_y, max_x, max_y]);
                    }
                }
            }
        }
        if let Some([cx0, cy0, cx1, cy1]) = box_pdf {
            if cx0 < widget_rect[2]
                && cx1 > widget_rect[0]
                && cy0 < widget_rect[3]
                && cy1 > widget_rect[1]
            {
                overlaps = true;
                break;
            }
        }
    }
    unsafe { (api.fpdf_text_close_page)(text_page) };
    overlaps
}

enum AnnotItem<'a> {
    Indirect(ObjectId, &'a Object, &'a Dictionary),
    Direct(&'a Object, &'a Dictionary),
}

fn collect_page_annots<'a>(doc: &'a Document, page_id: ObjectId) -> Option<Vec<AnnotItem<'a>>> {
    let page_dict = doc.get_dictionary(page_id).ok()?;
    let Ok(annots_raw) = page_dict.get(b"Annots") else {
        return Some(Vec::new());
    };
    let Some(Object::Array(arr)) = resolve_obj(doc, annots_raw) else {
        return None;
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        match item {
            Object::Reference(id) => {
                if let Ok(target) = doc.get_object(*id) {
                    if let Ok(dict) = target.as_dict() {
                        out.push(AnnotItem::Indirect(*id, item, dict));
                    }
                }
            }
            Object::Dictionary(dict) => {
                out.push(AnnotItem::Direct(item, dict));
            }
            _ => {}
        }
    }
    Some(out)
}

fn dict_is_widget(dict: &Dictionary) -> bool {
    dict.get(b"Subtype")
        .ok()
        .and_then(|o| o.as_name().ok())
        .map(|n| n == b"Widget")
        .unwrap_or(false)
}

fn widget_ft_is_sig(doc: &Document, dict: &Dictionary) -> bool {
    if let Ok(ft) = dict.get(b"FT").and_then(|o| o.as_name()) {
        return ft == b"Sig";
    }
    let mut cur_parent = dict.get(b"Parent").ok();
    for _ in 0..4 {
        let Some(p_raw) = cur_parent else {
            break;
        };
        let Some(Object::Dictionary(p_dict)) = resolve_obj(doc, p_raw) else {
            break;
        };
        if let Ok(ft) = p_dict.get(b"FT").and_then(|o| o.as_name()) {
            return ft == b"Sig";
        }
        cur_parent = p_dict.get(b"Parent").ok();
    }
    false
}

fn annot_has_sig_value(doc: &Document, dict: &Dictionary) -> bool {
    if let Some(v) = dict.get(b"V").ok().and_then(|o| resolve_obj(doc, o)) {
        if !matches!(v, Object::Null) {
            return true;
        }
    }
    let mut cur_parent = dict.get(b"Parent").ok();
    for _ in 0..4 {
        let Some(p_raw) = cur_parent else {
            break;
        };
        let Some(Object::Dictionary(p_dict)) = resolve_obj(doc, p_raw) else {
            break;
        };
        if let Some(v) = p_dict.get(b"V").ok().and_then(|o| resolve_obj(doc, o)) {
            if !matches!(v, Object::Null) {
                return true;
            }
        }
        cur_parent = p_dict.get(b"Parent").ok();
    }
    false
}

fn classify_incremental_diff(
    api: &PdfiumApi,
    rev_a_bytes: &[u8],
    rev_b_doc: &Document,
    mdp_perm: u32,
    password: Option<&str>,
) -> DiffVerdict {
    let Some(rev_a) = load_lopdf_for_verify(rev_a_bytes, password) else {
        return DiffVerdict::Unverifiable;
    };
    let pages_a = rev_a.get_pages();
    let pages_b = rev_b_doc.get_pages();
    if pages_a.len() != pages_b.len() {
        return DiffVerdict::ContentModified;
    }

    // 0. Check Catalog-level visual controls: /OCProperties (do NOT flag /NeedAppearances)
    let root_a = rev_a
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|o| resolve_obj(&rev_a, o))
        .and_then(|o| o.as_dict().ok());
    let root_b = rev_b_doc
        .trailer
        .get(b"Root")
        .ok()
        .and_then(|o| resolve_obj(rev_b_doc, o))
        .and_then(|o| o.as_dict().ok());
    let (Some(root_a), Some(root_b)) = (root_a, root_b) else {
        return DiffVerdict::Unverifiable;
    };
    let oc_same = match (root_a.get(b"OCProperties").ok(), root_b.get(b"OCProperties").ok()) {
        (None, None) => true,
        (Some(oa), Some(ob)) => {
            canonical_obj_hash(&rev_a, oa) == canonical_obj_hash(rev_b_doc, ob)
        }
        _ => false,
    };
    if !oc_same {
        return DiffVerdict::ContentModified;
    }

    let mut rev_a_pdfium: Option<Option<OwnedDoc>> = None;
    let mut added_sig_widget = false;
    let mut added_form_widget = false;
    let mut added_non_sig_annot = false;

    for (page_num, page_id_a) in pages_a {
        let Some(&page_id_b) = pages_b.get(&page_num) else {
            return DiffVerdict::ContentModified;
        };
        let page_idx = page_num.saturating_sub(1) as usize;

        // 1. Page geometry, boxes, rotation, UserUnit & transparency Group must remain identical
        let mut visible_box_obj: Option<Object> = None;
        for attr in [b"MediaBox".as_slice(), b"CropBox".as_slice()] {
            let va = resolve_page_attr(&rev_a, page_id_a, attr);
            let vb = resolve_page_attr(rev_b_doc, page_id_b, attr);
            let same = match (&va, &vb) {
                (None, None) => true,
                (Some(oa), Some(ob)) => {
                    canonical_obj_hash(&rev_a, oa) == canonical_obj_hash(rev_b_doc, ob)
                }
                _ => false,
            };
            if !same {
                return DiffVerdict::ContentModified;
            }
            if attr == b"CropBox" && va.is_some() {
                visible_box_obj = va;
            } else if attr == b"MediaBox" && visible_box_obj.is_none() {
                visible_box_obj = va;
            }
        }
        for attr in [
            b"BleedBox".as_slice(),
            b"TrimBox".as_slice(),
            b"ArtBox".as_slice(),
            b"Group".as_slice(),
        ] {
            let va = resolve_page_direct_attr(&rev_a, page_id_a, attr);
            let vb = resolve_page_direct_attr(rev_b_doc, page_id_b, attr);
            let same = match (&va, &vb) {
                (None, None) => true,
                (Some(oa), Some(ob)) => {
                    canonical_obj_hash(&rev_a, oa) == canonical_obj_hash(rev_b_doc, ob)
                }
                _ => false,
            };
            if !same {
                return DiffVerdict::ContentModified;
            }
        }
        let uu_a = resolve_page_direct_attr(&rev_a, page_id_a, b"UserUnit")
            .and_then(|o| pdf_num_f64(&o))
            .unwrap_or(1.0);
        let uu_b = resolve_page_direct_attr(rev_b_doc, page_id_b, b"UserUnit")
            .and_then(|o| pdf_num_f64(&o))
            .unwrap_or(1.0);
        if (uu_a - uu_b).abs() > 1e-6 {
            return DiffVerdict::ContentModified;
        }
        let rot_a = resolve_page_attr(&rev_a, page_id_a, b"Rotate")
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0);
        let rot_b = resolve_page_attr(rev_b_doc, page_id_b, b"Rotate")
            .and_then(|o| o.as_i64().ok())
            .unwrap_or(0);
        if rot_a != rot_b {
            return DiffVerdict::ContentModified;
        }

        let page_area = visible_box_obj
            .as_ref()
            .and_then(extract_box_area)
            .unwrap_or(0.0);

        // 2. Decoded page content stream(s) must remain byte-for-byte identical
        let content_same =
            rev_a.get_page_content(page_id_a) == rev_b_doc.get_page_content(page_id_b);
        if !content_same {
            return DiffVerdict::ContentModified;
        }

        // 3. Every existing page resource key must stay intact and unmodified; newly added
        // resource keys referenced by the page's content stream also count as content modification.
        let res_a = resolve_page_resources_subdicts(&rev_a, page_id_a);
        let res_b = resolve_page_resources_subdicts(rev_b_doc, page_id_b);
        for (sub_name, map_a) in &res_a {
            let Some(map_b) = res_b.get(sub_name) else {
                if !map_a.is_empty() {
                    return DiffVerdict::ContentModified;
                }
                continue;
            };
            for (res_key, obj_a) in map_a {
                let Some(obj_b) = map_b.get(res_key) else {
                    return DiffVerdict::ContentModified;
                };
                if canonical_obj_hash(&rev_a, obj_a) != canonical_obj_hash(rev_b_doc, obj_b) {
                    return DiffVerdict::ContentModified;
                }
            }
        }
        let mut used_names_cache: Option<Option<HashSet<Vec<u8>>>> = None;
        for (sub_name, map_b) in &res_b {
            let map_a = res_a.get(sub_name);
            for res_key in map_b.keys() {
                if map_a.map(|m| m.contains_key(res_key)).unwrap_or(false) {
                    continue;
                }
                let used = used_names_cache
                    .get_or_insert_with(|| collect_page_used_resource_names(&rev_a, page_id_a, &res_a));
                match used {
                    Some(names) => {
                        if names.contains(res_key) {
                            return DiffVerdict::ContentModified;
                        }
                    }
                    None => {
                        // Could not reliably decode page content while new resource keys were added
                        return DiffVerdict::ContentModified;
                    }
                }
            }
        }

        // 4. Check annotations: no deletions or unauthorized edits; classify new annotations
        let Some(annots_a) = collect_page_annots(&rev_a, page_id_a) else {
            return DiffVerdict::ContentModified;
        };
        let Some(annots_b) = collect_page_annots(rev_b_doc, page_id_b) else {
            return DiffVerdict::ContentModified;
        };

        let mut map_b_by_id: HashMap<ObjectId, (&Object, &Dictionary)> = HashMap::new();
        let mut direct_b: Vec<(&Object, &Dictionary)> = Vec::new();
        for item_b in &annots_b {
            match item_b {
                AnnotItem::Indirect(id, obj, dict) => {
                    map_b_by_id.insert(*id, (*obj, *dict));
                }
                AnnotItem::Direct(obj, dict) => {
                    direct_b.push((*obj, *dict));
                }
            }
        }

        let mut matched_ids: HashSet<ObjectId> = HashSet::new();
        let mut direct_a_count = 0usize;
        let same_annot_rect = |dict_a: &Dictionary, dict_b: &Dictionary| -> bool {
            match (
                extract_dict_rect_box(&rev_a, dict_a),
                extract_dict_rect_box(rev_b_doc, dict_b),
            ) {
                (Some(ra), Some(rb)) => (0..4).all(|i| (ra[i] - rb[i]).abs() <= 1e-3),
                (None, None) => !dict_a.has(b"Rect") && !dict_b.has(b"Rect"),
                _ => false,
            }
        };
        let check_fill_sig_rect = |dict_a: &Dictionary, dict_b: &Dictionary| -> bool {
            if same_annot_rect(dict_a, dict_b) {
                return true;
            }
            // If rect changed while filling, reject if > 50% of page
            if let Some((rw, rh)) = extract_dict_rect_dims(rev_b_doc, dict_b) {
                if page_area > 1.0 && (rw * rh) > page_area * 0.5 {
                    return false;
                }
            }
            true
        };
        let mut widget_covers_existing_text = |dict_b: &Dictionary| -> bool {
            let Some(rect) = extract_dict_rect_box(rev_b_doc, dict_b) else {
                return true;
            };
            let doc_opt = rev_a_pdfium.get_or_insert_with(|| {
                OwnedDoc::from_bytes(api, rev_a_bytes.to_vec(), password).ok()
            });
            match doc_opt {
                Some(d) => widget_rect_overlaps_page_text(api, d, page_idx, rect),
                None => true,
            }
        };
        let mut check_modified_existing = |dict_a: &Dictionary, dict_b: &Dictionary| -> bool {
            // Allow an existing unsigned /FT /Sig field to transition into a signed field
            let allowed_fill_sig = dict_is_widget(dict_a)
                && dict_is_widget(dict_b)
                && widget_ft_is_sig(&rev_a, dict_a)
                && widget_ft_is_sig(rev_b_doc, dict_b)
                && !annot_has_sig_value(&rev_a, dict_a)
                && annot_has_sig_value(rev_b_doc, dict_b)
                && check_fill_sig_rect(dict_a, dict_b);
            if allowed_fill_sig {
                added_sig_widget = true;
                return true;
            }
            // Allow filling an existing non-signature form field (keeping its /Rect; if it was
            // previously hidden and becomes visible, also verify it doesn't cover existing text).
            // DocMDP P=1 rejects `added_form_widget` below.
            let is_existing_form = dict_is_widget(dict_a)
                && dict_is_widget(dict_b)
                && !widget_ft_is_sig(&rev_a, dict_a)
                && !widget_ft_is_sig(rev_b_doc, dict_b)
                && same_annot_rect(dict_a, dict_b);
            if is_existing_form {
                let flags_a = dict_a
                    .get(b"F")
                    .ok()
                    .and_then(|o| resolve_obj(&rev_a, o))
                    .and_then(|o| o.as_i64().ok())
                    .unwrap_or(0);
                let unhidden_covering_text = (flags_a & 0x02) != 0
                    && widget_has_visible_appearance(rev_b_doc, dict_b)
                    && widget_covers_existing_text(dict_b);
                if !unhidden_covering_text {
                    added_form_widget = true;
                    return true;
                }
            }
            false
        };
        for item_a in &annots_a {
            match item_a {
                AnnotItem::Indirect(id_a, obj_a, dict_a) => {
                    let Some((obj_b, dict_b)) = map_b_by_id.get(id_a) else {
                        return DiffVerdict::ContentModified;
                    };
                    matched_ids.insert(*id_a);
                    if canonical_obj_hash(&rev_a, obj_a) != canonical_obj_hash(rev_b_doc, obj_b)
                        && !check_modified_existing(dict_a, dict_b)
                    {
                        return DiffVerdict::ContentModified;
                    }
                }
                AnnotItem::Direct(obj_a, dict_a) => {
                    let Some((obj_b, dict_b)) = direct_b.get(direct_a_count) else {
                        return DiffVerdict::ContentModified;
                    };
                    direct_a_count += 1;
                    if canonical_obj_hash(&rev_a, obj_a) != canonical_obj_hash(rev_b_doc, obj_b)
                        && !check_modified_existing(dict_a, dict_b)
                    {
                        return DiffVerdict::ContentModified;
                    }
                }
            }
        }

        let mut classify_new_annot = |dict_b: &Dictionary| -> bool {
            if dict_is_widget(dict_b) {
                if widget_ft_is_sig(rev_b_doc, dict_b) {
                    if let Some((rw, rh)) = extract_dict_rect_dims(rev_b_doc, dict_b) {
                        if page_area > 1.0 && (rw * rh) > page_area * 0.5 {
                            return false;
                        }
                    }
                    added_sig_widget = true;
                } else {
                    if widget_has_visible_appearance(rev_b_doc, dict_b)
                        && widget_covers_existing_text(dict_b)
                    {
                        return false;
                    }
                    added_form_widget = true;
                }
            } else {
                added_non_sig_annot = true;
            }
            true
        };

        for item_b in &annots_b {
            if let AnnotItem::Indirect(id_b, _, dict_b) = item_b {
                if matched_ids.contains(id_b) {
                    continue;
                }
                if !classify_new_annot(dict_b) {
                    return DiffVerdict::ContentModified;
                }
            }
        }
        for (_, dict_b) in direct_b.into_iter().skip(direct_a_count) {
            if !classify_new_annot(dict_b) {
                return DiffVerdict::ContentModified;
            }
        }
    }

    if mdp_perm == 1 && (added_sig_widget || added_form_widget || added_non_sig_annot) {
        return DiffVerdict::ContentModified;
    }
    if mdp_perm == 2 && added_non_sig_annot {
        return DiffVerdict::ContentModified;
    }
    let _ = added_form_widget;
    DiffVerdict::PermittedForSigning
}

pub fn verify_pdf_signatures(pdf_bytes: &[u8]) -> PdfResult<Vec<PdfSignatureStatus>> {
    with_pdfium(|api| {
        let doc = OwnedDoc::from_bytes(api, pdf_bytes.to_vec(), None)?;
        verify_pdf_signatures_with_doc(api, &doc, pdf_bytes)
    })
}

#[cfg(all(test, windows))]
pub fn build_test_pkcs7_sha1_pdf(clean_pdf_bytes: &[u8], cn: &str) -> PdfResult<Vec<u8>> {
    let cert = win_crypto::acquire_signing_cert(&SignCertSource::SelfSigned {
        common_name: cn.to_string(),
    })?;
    let mut lo_doc = Document::load_mem(clean_pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;
    let pages_map = lo_doc.get_pages();
    let page_id = *pages_map.get(&1).ok_or_else(|| PdfError::PageOutOfRange(0, 0))?;

    let mut sig_dict = Dictionary::new();
    sig_dict.set(b"Type", Object::Name(b"Sig".to_vec()));
    sig_dict.set(b"Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
    sig_dict.set(b"SubFilter", Object::Name(b"adbe.pkcs7.sha1".to_vec()));
    sig_dict.set(b"Name", encode_pdf_string(cn));
    sig_dict.set(b"M", Object::String(b"D:20261210003101+07'00'".to_vec(), StringFormat::Literal));
    sig_dict.set(
        b"ByteRange",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
        ]),
    );
    sig_dict.set(
        b"Contents",
        Object::String(vec![0u8; SIG_CONTENTS_BYTES], StringFormat::Hexadecimal),
    );
    let sig_id = lo_doc.add_object(sig_dict);

    let mut widget_dict = Dictionary::new();
    widget_dict.set(b"Type", Object::Name(b"Annot".to_vec()));
    widget_dict.set(b"Subtype", Object::Name(b"Widget".to_vec()));
    widget_dict.set(b"FT", Object::Name(b"Sig".to_vec()));
    widget_dict.set(b"T", encode_pdf_string("Sha1Sig1"));
    widget_dict.set(b"V", Object::Reference(sig_id));
    widget_dict.set(b"P", Object::Reference(page_id));
    widget_dict.set(
        b"Rect",
        Object::Array(vec![
            Object::Real(100.0),
            Object::Real(100.0),
            Object::Real(260.0),
            Object::Real(170.0),
        ]),
    );
    widget_dict.set(b"F", Object::Integer(132));
    let widget_id = lo_doc.add_object(widget_dict);

    if let Ok(page_dict) = lo_doc.get_dictionary_mut(page_id) {
        page_dict.set(b"Annots", Object::Array(vec![Object::Reference(widget_id)]));
    }
    let root_id = lo_doc.trailer.get(b"Root").and_then(|o| o.as_reference()).unwrap();
    let mut acro = Dictionary::new();
    acro.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)]));
    acro.set(b"SigFlags", Object::Integer(3));
    let acro_id = lo_doc.add_object(acro);
    if let Ok(root_dict) = lo_doc.get_dictionary_mut(root_id) {
        root_dict.set(b"AcroForm", Object::Reference(acro_id));
    }

    let mut pdf_bytes = Vec::new();
    lo_doc
        .save_to(&mut pdf_bytes)
        .map_err(|e| PdfError::Other(format!("lopdf save_to failed: {e}")))?;

    let hex_len = SIG_CONTENTS_BYTES * 2;
    let mut needle = Vec::with_capacity(hex_len + 2);
    needle.push(b'<');
    needle.resize(hex_len + 1, b'0');
    needle.push(b'>');
    let c_start = find_subslice(&pdf_bytes, &needle).unwrap();
    let c_end = c_start + needle.len();
    let br_needle = BYTE_RANGE_PLACEHOLDER.as_bytes();
    let br_pos = find_subslice(&pdf_bytes, br_needle).unwrap();
    let mut br_real = format!("[0 {} {} {}]", c_start, c_end, pdf_bytes.len() - c_end);
    while br_real.len() < br_needle.len() {
        br_real.push(' ');
    }
    pdf_bytes[br_pos..br_pos + br_needle.len()].copy_from_slice(br_real.as_bytes());

    let sha1 = win_crypto::compute_hash("SHA1", &[&pdf_bytes[..c_start], &pdf_bytes[c_end..]])
        .ok_or_else(|| PdfError::Other("SHA1 hash failed".into()))?;
    let der = win_crypto::sign_attached_cms_for_test(&cert, &sha1)?;
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let dst = &mut pdf_bytes[c_start + 1..c_start + 1 + der.len() * 2];
    for (i, &b) in der.iter().enumerate() {
        dst[i * 2] = HEX[(b >> 4) as usize];
        dst[i * 2 + 1] = HEX[(b & 0x0F) as usize];
    }
    Ok(pdf_bytes)
}

#[cfg(all(test, windows))]
fn write_pdf_object_bytes(out: &mut Vec<u8>, obj: &Object) {
    match obj {
        Object::Null => out.extend_from_slice(b"null"),
        Object::Boolean(b) => out.extend_from_slice(if *b { b"true" } else { b"false" }),
        Object::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
        Object::Real(r) => out.extend_from_slice(format!("{r}").as_bytes()),
        Object::Name(n) => {
            out.push(b'/');
            out.extend_from_slice(n);
        }
        Object::String(bytes, StringFormat::Hexadecimal) => {
            const HEX: &[u8; 16] = b"0123456789ABCDEF";
            out.push(b'<');
            for &b in bytes {
                out.push(HEX[(b >> 4) as usize]);
                out.push(HEX[(b & 0x0F) as usize]);
            }
            out.push(b'>');
        }
        Object::String(bytes, StringFormat::Literal) => {
            out.push(b'(');
            for &b in bytes {
                match b {
                    b'\\' | b'(' | b')' => {
                        out.push(b'\\');
                        out.push(b);
                    }
                    b'\r' => out.extend_from_slice(b"\\r"),
                    b'\n' => out.extend_from_slice(b"\\n"),
                    other => out.push(other),
                }
            }
            out.push(b')');
        }
        Object::Array(arr) => {
            out.push(b'[');
            for (idx, item) in arr.iter().enumerate() {
                if idx > 0 {
                    out.push(b' ');
                }
                write_pdf_object_bytes(out, item);
            }
            out.push(b']');
        }
        Object::Dictionary(dict) => {
            out.extend_from_slice(b"<<");
            for (k, v) in dict.iter() {
                out.push(b'/');
                out.extend_from_slice(k);
                out.push(b' ');
                write_pdf_object_bytes(out, v);
            }
            out.extend_from_slice(b">>");
        }
        Object::Stream(stream) => {
            let mut d = stream.dict.clone();
            d.set(b"Length", Object::Integer(stream.content.len() as i64));
            write_pdf_object_bytes(out, &Object::Dictionary(d));
            out.extend_from_slice(b"\nstream\n");
            out.extend_from_slice(&stream.content);
            out.extend_from_slice(b"\nendstream");
        }
        Object::Reference((id, gen)) => {
            out.extend_from_slice(format!("{} {} R", id, gen).as_bytes());
        }
    }
}

#[cfg(all(test, windows))]
fn find_last_startxref(pdf_bytes: &[u8]) -> Option<usize> {
    let tag = b"startxref";
    let pos = pdf_bytes
        .windows(tag.len())
        .rposition(|w| w == tag)?;
    let rest = &pdf_bytes[pos + tag.len()..];
    let text = std::str::from_utf8(rest).ok()?;
    text.split_whitespace().next()?.parse::<usize>().ok()
}

#[cfg(all(test, windows))]
pub fn append_incremental_signature_for_test(
    base_pdf: &[u8],
    signer_cn: &str,
    field_name: &str,
    also_tamper_page_content: bool,
) -> PdfResult<Vec<u8>> {
    let cert = win_crypto::acquire_signing_cert(&SignCertSource::SelfSigned {
        common_name: signer_cn.to_string(),
    })?;
    let lo_doc = Document::load_mem(base_pdf)
        .map_err(|e| PdfError::Other(format!("lopdf load_mem failed: {e}")))?;
    let root_id = lo_doc
        .trailer
        .get(b"Root")
        .and_then(|o| o.as_reference())
        .map_err(|e| PdfError::Other(format!("Missing /Root: {e}")))?;
    let page_id = *lo_doc
        .get_pages()
        .get(&1)
        .ok_or_else(|| PdfError::PageOutOfRange(0, 0))?;
    let prev_xref = find_last_startxref(base_pdf)
        .ok_or_else(|| PdfError::Other("Missing startxref in base_pdf".into()))?;

    let mut next_num = lo_doc.max_id + 1;
    let sig_id: ObjectId = (next_num, 0);
    next_num += 1;
    let widget_id: ObjectId = (next_num, 0);
    next_num += 1;

    let mut inc_objects: Vec<(ObjectId, Object)> = Vec::new();

    // 1. Page dict (+ optional content tamper + updated /Annots)
    let mut page_dict = lo_doc
        .get_dictionary(page_id)
        .map_err(|e| PdfError::Other(format!("Missing page dict: {e}")))?
        .clone();
    if also_tamper_page_content {
        let tamper_id: ObjectId = (next_num, 0);
        next_num += 1;
        let payload = b"q 0 0 0 rg BT /F1 12 Tf 72 720 Td (TAMPERED_BETWEEN_SIGS) Tj ET Q\n".to_vec();
        let tamper_stream = lopdf::Stream::new(Dictionary::new(), payload);
        inc_objects.push((tamper_id, Object::Stream(tamper_stream)));
        match page_dict.get(b"Contents").ok().cloned() {
            Some(Object::Array(mut arr)) => {
                arr.push(Object::Reference(tamper_id));
                page_dict.set(b"Contents", Object::Array(arr));
            }
            Some(Object::Reference(cid)) => {
                page_dict.set(
                    b"Contents",
                    Object::Array(vec![Object::Reference(cid), Object::Reference(tamper_id)]),
                );
            }
            _ => {
                page_dict.set(b"Contents", Object::Reference(tamper_id));
            }
        }
    }

    match page_dict.get(b"Annots").ok().cloned() {
        Some(Object::Reference(annots_id)) => {
            if let Ok(Object::Array(arr)) = lo_doc.get_object(annots_id) {
                let mut next_arr = arr.clone();
                next_arr.push(Object::Reference(widget_id));
                inc_objects.push((annots_id, Object::Array(next_arr)));
            }
        }
        Some(Object::Array(mut arr)) => {
            arr.push(Object::Reference(widget_id));
            page_dict.set(b"Annots", Object::Array(arr));
        }
        _ => {
            page_dict.set(b"Annots", Object::Array(vec![Object::Reference(widget_id)]));
        }
    }
    inc_objects.push((page_id, Object::Dictionary(page_dict)));

    // 2. Update Catalog /AcroForm
    let mut root_dict = lo_doc
        .get_dictionary(root_id)
        .map_err(|e| PdfError::Other(format!("Missing /Root dict: {e}")))?
        .clone();
    match root_dict.get(b"AcroForm").ok().cloned() {
        Some(Object::Reference(acro_id)) => {
            if let Ok(acro_orig) = lo_doc.get_dictionary(acro_id) {
                let mut acro = acro_orig.clone();
                acro.set(b"SigFlags", Object::Integer(3));
                match acro.get_mut(b"Fields") {
                    Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                    _ => acro.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)])),
                }
                inc_objects.push((acro_id, Object::Dictionary(acro)));
            }
        }
        Some(Object::Dictionary(mut acro)) => {
            acro.set(b"SigFlags", Object::Integer(3));
            match acro.get_mut(b"Fields") {
                Ok(Object::Array(fields)) => fields.push(Object::Reference(widget_id)),
                _ => acro.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)])),
            }
            root_dict.set(b"AcroForm", Object::Dictionary(acro));
            inc_objects.push((root_id, Object::Dictionary(root_dict)));
        }
        _ => {
            let mut acro = Dictionary::new();
            acro.set(b"Fields", Object::Array(vec![Object::Reference(widget_id)]));
            acro.set(b"SigFlags", Object::Integer(3));
            let acro_id = (next_num, 0);
            next_num += 1;
            inc_objects.push((acro_id, Object::Dictionary(acro)));
            root_dict.set(b"AcroForm", Object::Reference(acro_id));
            inc_objects.push((root_id, Object::Dictionary(root_dict)));
        }
    }

    // 3. New Sig + Widget dictionaries
    let mut sig_dict = Dictionary::new();
    sig_dict.set(b"Type", Object::Name(b"Sig".to_vec()));
    sig_dict.set(b"Filter", Object::Name(b"Adobe.PPKLite".to_vec()));
    sig_dict.set(b"SubFilter", Object::Name(b"adbe.pkcs7.detached".to_vec()));
    sig_dict.set(b"Name", encode_pdf_string(signer_cn));
    sig_dict.set(
        b"M",
        Object::String(b"D:20261215105500+07'00'".to_vec(), StringFormat::Literal),
    );
    sig_dict.set(
        b"ByteRange",
        Object::Array(vec![
            Object::Integer(0),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
            Object::Integer(1_000_000_000),
        ]),
    );
    sig_dict.set(
        b"Contents",
        Object::String(vec![0u8; SIG_CONTENTS_BYTES], StringFormat::Hexadecimal),
    );
    inc_objects.push((sig_id, Object::Dictionary(sig_dict)));

    let mut widget_dict = Dictionary::new();
    widget_dict.set(b"Type", Object::Name(b"Annot".to_vec()));
    widget_dict.set(b"Subtype", Object::Name(b"Widget".to_vec()));
    widget_dict.set(b"FT", Object::Name(b"Sig".to_vec()));
    widget_dict.set(b"T", encode_pdf_string(field_name));
    widget_dict.set(b"V", Object::Reference(sig_id));
    widget_dict.set(b"P", Object::Reference(page_id));
    widget_dict.set(
        b"Rect",
        Object::Array(vec![
            Object::Real(60.0),
            Object::Real(60.0),
            Object::Real(210.0),
            Object::Real(120.0),
        ]),
    );
    widget_dict.set(b"F", Object::Integer(132));
    inc_objects.push((widget_id, Object::Dictionary(widget_dict)));

    // 4. Serialize incremental objects + xref + trailer appended after base_pdf
    let mut out = base_pdf.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let append_start = out.len();

    inc_objects.sort_by_key(|(id, _)| id.0);
    let mut offsets: Vec<(ObjectId, usize)> = Vec::with_capacity(inc_objects.len());
    for (id, obj) in &inc_objects {
        offsets.push((*id, out.len()));
        out.extend_from_slice(format!("{} {} obj\n", id.0, id.1).as_bytes());
        write_pdf_object_bytes(&mut out, obj);
        out.extend_from_slice(b"\nendobj\n");
    }

    let xref_offset = out.len();
    out.extend_from_slice(b"xref\n");
    for (id, off) in &offsets {
        out.extend_from_slice(format!("{} 1\n{:010} {:05} n \n", id.0, off, id.1).as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<</Size {}/Prev {}/Root {} {} R>>\nstartxref\n{}\n%%EOF\n",
            next_num, prev_xref, root_id.0, root_id.1, xref_offset
        )
        .as_bytes(),
    );

    // 5. Patch ByteRange & detached PKCS#7 signature inside appended tail only
    let hex_len = SIG_CONTENTS_BYTES * 2;
    let mut needle = Vec::with_capacity(hex_len + 2);
    needle.push(b'<');
    needle.resize(hex_len + 1, b'0');
    needle.push(b'>');
    let rel_c_start = find_subslice(&out[append_start..], &needle)
        .ok_or_else(|| PdfError::Other("Failed to locate incremental /Contents placeholder".into()))?;
    let c_start = append_start + rel_c_start;
    let c_end = c_start + needle.len();

    let br_needle = BYTE_RANGE_PLACEHOLDER.as_bytes();
    let rel_br_pos = find_subslice(&out[append_start..], br_needle)
        .ok_or_else(|| PdfError::Other("Failed to locate incremental /ByteRange placeholder".into()))?;
    let br_pos = append_start + rel_br_pos;
    let mut br_real = format!("[0 {} {} {}]", c_start, c_end, out.len() - c_end);
    while br_real.len() < br_needle.len() {
        br_real.push(' ');
    }
    out[br_pos..br_pos + br_needle.len()].copy_from_slice(br_real.as_bytes());

    let der = win_crypto::sign_detached_pkcs7(&cert, &out[0..c_start], &out[c_end..])?;
    if der.len() > SIG_CONTENTS_BYTES {
        return Err(PdfError::Other("Incremental signature exceeds placeholder".into()));
    }
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let dst = &mut out[c_start + 1..c_start + 1 + der.len() * 2];
    for (i, &b) in der.iter().enumerate() {
        dst[i * 2] = HEX[(b >> 4) as usize];
        dst[i * 2 + 1] = HEX[(b & 0x0F) as usize];
    }

    Ok(out)
}

#[cfg(all(test, windows))]
pub fn sign_detached_for_test(cn: &str, p1: &[u8], p2: &[u8]) -> PdfResult<Vec<u8>> {
    let cert = win_crypto::acquire_signing_cert(&SignCertSource::SelfSigned {
        common_name: cn.to_string(),
    })?;
    win_crypto::sign_detached_pkcs7(&cert, p1, p2)
}
