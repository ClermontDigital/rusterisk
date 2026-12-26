//! Certificates for tests. Each one is made when a test runs, and its key is never kept in a file
//! of the repository.
//!
//! The tests beside the code use this file as well.

#![allow(dead_code, clippy::indexing_slicing, clippy::unwrap_used)]

use std::time::Duration;

use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, CustomExtension, DistinguishedName,
    DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose,
    PKCS_ECDSA_P256_SHA256, PKCS_RSA_SHA256, PublicKeyData, RsaKeySize,
};

/// Somebody who signs certificates: a root, and one between it and the certificates, as the
/// authorities of the web have it.
pub struct Authority {
    root: CertifiedIssuer<'static, KeyPair>,
    between: CertifiedIssuer<'static, KeyPair>,
}

/// A certificate with its key.
pub struct Made {
    /// The certificate, and then the one that leads to the root.
    pub der: Vec<Vec<u8>>,
    /// The same, as text.
    pub certificates: Vec<String>,
    /// The key, as text.
    pub key: String,
    public: Vec<u8>,
}

/// A key as most tests use it, because it is made quickly.
pub fn key() -> KeyPair {
    KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).unwrap()
}

/// A key of the kind that the certificates of a site have. Making one takes a while.
pub fn rsa_key() -> KeyPair {
    KeyPair::generate_rsa_for(&PKCS_RSA_SHA256, RsaKeySize::_2048).unwrap()
}

fn signer(name: &str) -> CertificateParams {
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    params.distinguished_name.push(DnType::CommonName, name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![
        KeyUsagePurpose::DigitalSignature,
        KeyUsagePurpose::KeyCertSign,
        KeyUsagePurpose::CrlSign,
    ];
    params
}

impl Authority {
    pub fn new(name: &str) -> Self {
        let root = CertifiedIssuer::self_signed(signer(&format!("{name} root")), key()).unwrap();
        let issuer: &Issuer<'static, KeyPair> = &root;
        let between = signer(&format!("{name} between"));
        let between = CertifiedIssuer::signed_by(between, key(), issuer).unwrap();
        Self { root, between }
    }

    /// What `roots.pem` has for it.
    pub fn root(&self) -> String {
        self.root.pem()
    }

    /// A certificate for a name, from one second since 1970 to another.
    pub fn issue(&self, name: &str, begins: u64, ends: u64) -> Made {
        self.issue_for(&key(), name, begins, ends)
    }

    pub fn issue_for(&self, key: &KeyPair, name: &str, begins: u64, ends: u64) -> Made {
        let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
        params.not_before = rcgen::date_time_ymd(1970, 1, 1) + Duration::from_secs(begins);
        params.not_after = rcgen::date_time_ymd(1970, 1, 1) + Duration::from_secs(ends);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let issuer: &Issuer<'static, KeyPair> = &self.between;
        let certificate = params.signed_by(key, issuer).unwrap();
        Made {
            der: vec![certificate.der().to_vec(), self.between.der().to_vec()],
            certificates: vec![certificate.pem(), self.between.pem()],
            key: key.serialize_pem(),
            public: key.subject_public_key_info(),
        }
    }
}

/// The certificate with which a site proves to an authority that a name is its own (RFC 8737). It
/// has signed itself, and it carries a mark that an ordinary client refuses.
pub fn proof(name: &str) -> Made {
    let key = key();
    let mut params = CertificateParams::new(vec![name.to_owned()]).unwrap();
    params.custom_extensions = vec![CustomExtension::new_acme_identifier(&[7; 32])];
    let certificate = params.self_signed(&key).unwrap();
    Made {
        der: vec![certificate.der().to_vec()],
        certificates: vec![certificate.pem()],
        key: key.serialize_pem(),
        public: key.subject_public_key_info(),
    }
}

impl Made {
    /// A file as the front reads it: the key, the certificate, and what leads to the root.
    pub fn file(&self) -> String {
        [self.key.as_str(), self.certificates.concat().as_str()].concat()
    }

    /// The same with the key at the end.
    pub fn key_last(&self) -> String {
        [self.certificates.concat().as_str(), self.key.as_str()].concat()
    }

    /// Without the certificate that leads to the root.
    pub fn alone(&self) -> String {
        [self.key.as_str(), self.certificates[0].as_str()].concat()
    }

    /// The public key with its kind, as the certificate has it.
    pub fn public_key(&self) -> &[u8] {
        &self.public
    }
}
