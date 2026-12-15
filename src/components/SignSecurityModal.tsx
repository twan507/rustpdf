import React, { useEffect, useState } from "react";
import { CheckCircle2, FileKey2, ShieldAlert, ShieldCheck, XCircle } from "lucide-react";
import { pdfApi } from "../api/pdfApi";
import { strings, type Lang } from "../i18n/vi";
import type {
  DocInfo,
  NormRect,
  PdfSignatureStatus,
  SignCertSource,
  SigningCertInfo,
} from "../types";

export interface SignSecurityModalProps {
  lang: Lang;
  modal: "digital_sign" | "verify_sig" | null;
  doc: DocInfo | null;
  currentPage: number;
  focusedSigIndex?: number | null;
  onJumpToPage?: (pageIndex: number) => void;
  onOpenRestoredFile?: (path: string) => void;
  onClose: () => void;
  onDocUpdated: (doc: DocInfo, toast?: string, editedPage?: number) => void;
  onNotify: (msg: string) => void;
}

type CertSourceKind = "windows_store" | "pfx_file" | "self_signed";
type StampPositionKey = "br" | "bl" | "tr";

const STAMP_POS_RECTS: Record<StampPositionKey, NormRect> = {
  br: { x: 0.62, y: 0.84, w: 0.34, h: 0.12 },
  bl: { x: 0.04, y: 0.84, w: 0.34, h: 0.12 },
  tr: { x: 0.62, y: 0.04, w: 0.34, h: 0.12 },
};

export const SignSecurityModal: React.FC<SignSecurityModalProps> = ({
  lang,
  modal,
  doc,
  currentPage,
  focusedSigIndex = null,
  onJumpToPage,
  onOpenRestoredFile,
  onClose,
  onDocUpdated,
  onNotify,
}) => {
  const t = strings[lang];

  const [storeCerts, setStoreCerts] = useState<SigningCertInfo[]>([]);
  const [sourceKind, setSourceKind] = useState<CertSourceKind>("self_signed");
  const [selectedThumbprint, setSelectedThumbprint] = useState("");
  const [pfxPath, setPfxPath] = useState("");
  const [pfxPassword, setPfxPassword] = useState("");
  const [commonName, setCommonName] = useState("RustPDF Signer");
  const [reason, setReason] = useState<string>(t.digSignReasonDefault);
  const [location, setLocation] = useState<string>(t.digSignLocationDefault);
  const [stampPos, setStampPos] = useState<StampPositionKey>("br");
  const [submitting, setSubmitting] = useState(false);

  const [signatures, setSignatures] = useState<PdfSignatureStatus[]>([]);
  const [loadingVerify, setLoadingVerify] = useState(false);

  useEffect(() => {
    setReason(t.digSignReasonDefault);
    setLocation(t.digSignLocationDefault);
  }, [lang, t.digSignReasonDefault, t.digSignLocationDefault]);

  useEffect(() => {
    if (!modal || !doc) return;
    let alive = true;

    if (modal === "digital_sign") {
      pdfApi
        .listSigningCerts()
        .then((certs) => {
          if (!alive) return;
          setStoreCerts(certs);
          if (certs.length > 0) {
            setSourceKind("windows_store");
            setSelectedThumbprint(certs[0].thumbprint);
          } else {
            setSourceKind("self_signed");
            setSelectedThumbprint("");
          }
        })
        .catch(() => {
          if (!alive) return;
          setStoreCerts([]);
          setSourceKind("self_signed");
        });
    } else if (modal === "verify_sig") {
      setLoadingVerify(true);
      pdfApi
        .verifyPdfSignatures(doc.doc_id)
        .then((list) => {
          if (alive) setSignatures(list);
        })
        .catch((err) => {
          if (alive) {
            setSignatures([]);
            onNotify(t.errGeneric(String(err)));
          }
        })
        .finally(() => {
          if (alive) setLoadingVerify(false);
        });
    }

    return () => {
      alive = false;
    };
  }, [modal, doc, onNotify, t]);

  if (!modal || !doc) return null;

  const canSign =
    !submitting &&
    (sourceKind === "self_signed"
      ? commonName.trim().length > 0
      : sourceKind === "windows_store"
      ? selectedThumbprint.length > 0
      : pfxPath.length > 0);

  const handleSignSubmit = async () => {
    if (!canSign) return;
    setSubmitting(true);
    try {
      let source: SignCertSource;
      let signerLabel: string;

      if (sourceKind === "windows_store") {
        const picked = storeCerts.find((c) => c.thumbprint === selectedThumbprint);
        source = { kind: "windows_store", thumbprint: selectedThumbprint };
        signerLabel = picked?.subject_cn || commonName.trim() || "Signer";
      } else if (sourceKind === "pfx_file") {
        source = { kind: "pfx_file", pfx_path: pfxPath, password: pfxPassword };
        signerLabel = pfxPath.split(/[\\/]/).pop()?.replace(/\.(pfx|p12)$/i, "") || "Signer";
      } else {
        const cn = commonName.trim() || "RustPDF Signer";
        source = { kind: "self_signed", common_name: cn };
        signerLabel = cn;
      }

      const updated = await pdfApi.signPdf(doc.doc_id, {
        source,
        page_index: currentPage,
        rect: STAMP_POS_RECTS[stampPos],
        signer_label: signerLabel,
        reason: reason.trim(),
        location: location.trim(),
        stamp_png_bytes: null,
      });

      onDocUpdated(updated, t.toastDigitallySigned, currentPage);
      onClose();
    } catch (err) {
      onNotify(t.errGeneric(String(err)));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
            {modal === "digital_sign" ? <FileKey2 size={16} /> : <ShieldCheck size={16} />}
            {modal === "digital_sign" ? t.digSignTitle : t.verifySigTitle}
          </span>
          <button type="button" className="icon-btn" onClick={onClose}>
            ✕
          </button>
        </div>

        <div className="modal-body">
          {modal === "digital_sign" && (
            <>
              {/* Certificate Source Selector */}
              <div className="field-row">
                <label>{t.digSignSourceLabel}</label>
                <div className="floating-row">
                  <button
                    type="button"
                    data-tool="sign-source-store"
                    className={sourceKind === "windows_store" ? "primary-btn" : "secondary-btn"}
                    style={{ flex: 1, justifyContent: "center" }}
                    onClick={() => setSourceKind("windows_store")}
                  >
                    {t.digSignSourceStore}
                  </button>
                  <button
                    type="button"
                    data-tool="sign-source-pfx"
                    className={sourceKind === "pfx_file" ? "primary-btn" : "secondary-btn"}
                    style={{ flex: 1, justifyContent: "center" }}
                    onClick={() => setSourceKind("pfx_file")}
                  >
                    {t.digSignSourcePfx}
                  </button>
                  <button
                    type="button"
                    data-tool="sign-source-self"
                    className={sourceKind === "self_signed" ? "primary-btn" : "secondary-btn"}
                    style={{ flex: 1, justifyContent: "center" }}
                    onClick={() => setSourceKind("self_signed")}
                  >
                    {t.digSignSourceSelf}
                  </button>
                </div>
              </div>

              {sourceKind === "windows_store" && (
                <div className="field-row">
                  {storeCerts.length === 0 ? (
                    <div
                      className="inspector-stat-pill"
                      style={{ display: "flex", alignItems: "center", gap: 8 }}
                    >
                      <ShieldAlert size={15} />
                      <span>{t.digSignNoStoreCerts}</span>
                    </div>
                  ) : (
                    <select
                      value={selectedThumbprint}
                      onChange={(e) => setSelectedThumbprint(e.target.value)}
                    >
                      {storeCerts.map((c) => (
                        <option key={c.thumbprint} value={c.thumbprint}>
                          {c.subject_cn} ({c.issuer_cn} · {c.valid_until})
                        </option>
                      ))}
                    </select>
                  )}
                </div>
              )}

              {sourceKind === "pfx_file" && (
                <>
                  <div className="floating-row">
                    <button
                      type="button"
                      className="secondary-btn"
                      onClick={async () => {
                        const picked = await pdfApi.pickPfxFile();
                        if (picked && !Array.isArray(picked)) {
                          setPfxPath(picked);
                        }
                      }}
                    >
                      {t.digSignPfxPick}
                    </button>
                    {pfxPath && (
                      <span
                        style={{
                          fontSize: 11.5,
                          color: "var(--text-muted)",
                          wordBreak: "break-all",
                          flex: 1,
                        }}
                      >
                        {pfxPath}
                      </span>
                    )}
                  </div>
                  <div className="field-row">
                    <label>{t.passwordLabel}</label>
                    <input
                      type="password"
                      className="input"
                      value={pfxPassword}
                      onChange={(e) => setPfxPassword(e.target.value)}
                    />
                  </div>
                </>
              )}

              {sourceKind === "self_signed" && (
                <div className="field-row">
                  <label>{t.digSignCommonName}</label>
                  <input
                    className="input"
                    data-tool="sign-common-name"
                    value={commonName}
                    onChange={(e) => setCommonName(e.target.value)}
                  />
                </div>
              )}

              <div className="floating-row">
                <div className="field-row" style={{ flex: 1 }}>
                  <label>{t.digSignReason}</label>
                  <input
                    className="input"
                    value={reason}
                    onChange={(e) => setReason(e.target.value)}
                  />
                </div>
                <div className="field-row" style={{ flex: 1 }}>
                  <label>{t.digSignLocation}</label>
                  <input
                    className="input"
                    value={location}
                    onChange={(e) => setLocation(e.target.value)}
                  />
                </div>
              </div>

              <div className="field-row">
                <label>{t.digSignPosition}</label>
                <select
                  value={stampPos}
                  onChange={(e) => setStampPos(e.target.value as StampPositionKey)}
                >
                  <option value="br">{t.digSignPosBR}</option>
                  <option value="bl">{t.digSignPosBL}</option>
                  <option value="tr">{t.digSignPosTR}</option>
                </select>
              </div>
            </>
          )}

          {modal === "verify_sig" && (
            <>
              {loadingVerify ? (
                <div style={{ fontSize: 12, color: "var(--text-muted)" }}>{t.applying}</div>
              ) : signatures.length === 0 ? (
                <div className="inspector-stat-pill">{t.verifySigEmpty}</div>
              ) : (
                <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                  {signatures.map((sig, idx) => {
                    const isCryptoOk = sig.byte_range_valid && sig.crypto_valid;
                    const isContentModified =
                      isCryptoOk &&
                      (sig.subsequent_changes === "content_modified" ||
                        sig.status_detail === "valid_content_modified");
                    const isSubsequentSigs =
                      isCryptoOk &&
                      !isContentModified &&
                      sig.covers_whole_document === false &&
                      (sig.subsequent_changes === "subsequent_signatures" ||
                        sig.status_detail === "valid_subsequent_signatures");
                    const isValid = isCryptoOk && !isContentModified;
                    const isUntrusted = isValid && sig.trust_status === "untrusted";
                    const isFocused = focusedSigIndex === idx;
                    const badgeClass = !isValid ? "invalid" : isUntrusted ? "untrusted" : "valid";
                    const badgeLabel = !isValid
                      ? t.verifySigInvalid
                      : isUntrusted
                      ? t.verifySigValidUntrusted
                      : t.verifySigValidTrusted;
                    return (
                      <div
                        key={`${sig.field_name}-${idx}`}
                        className={`sig-status-card ${isValid ? "valid" : "invalid"}${isUntrusted ? " untrusted" : ""}${isFocused ? " focused" : ""}`}
                      >
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            flexWrap: "wrap",
                          }}
                        >
                          <span className={`sig-status-badge ${badgeClass}`}>
                            {!isValid ? (
                              <XCircle size={13} />
                            ) : isUntrusted ? (
                              <ShieldAlert size={13} />
                            ) : (
                              <CheckCircle2 size={13} />
                            )}
                            {badgeLabel}
                          </span>
                          <span style={{ fontSize: 11, color: "var(--text-muted)" }}>
                            {sig.is_timestamp ? t.verifySigTimestampBadge : sig.sub_filter}
                          </span>
                        </div>
                        <div style={{ fontSize: 12.5, fontWeight: 700 }}>
                          {t.verifySigSigner}: {sig.signer_cn || sig.field_name}
                        </div>
                        {sig.issuer_cn && (
                          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                            {t.verifySigIssuer}: {sig.issuer_cn}
                          </div>
                        )}
                        {(sig.cert_valid_from || sig.cert_valid_to) && (
                          <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                            {t.verifySigCertValidity}: {sig.cert_valid_from || "?"} — {sig.cert_valid_to || "?"}
                          </div>
                        )}
                        <div style={{ fontSize: 11.5, color: "var(--text-muted)" }}>
                          {!sig.byte_range_valid
                            ? t.verifySigModifiedByteRange
                            : !sig.crypto_valid
                            ? t.verifySigInvalid
                            : isContentModified
                            ? t.verifySigContentModifiedAfter
                            : isSubsequentSigs
                            ? t.verifySigSubsequentSigs
                            : sig.covers_whole_document === false
                            ? t.verifySigPartialRev
                            : t.verifySigWholeDoc}
                        </div>
                        {!sig.byte_range_valid && (
                          <div style={{ fontSize: 11, color: "var(--text-muted)", fontStyle: "italic" }}>
                            {t.verifySigUnrecoverableHint}
                          </div>
                        )}
                        {sig.reason && (
                          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                            {t.digSignReason}: {sig.reason}
                          </div>
                        )}
                        {sig.location && (
                          <div style={{ fontSize: 12, color: "var(--text-muted)" }}>
                            {t.digSignLocation}: {sig.location}
                          </div>
                        )}
                        <div
                          style={{
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "space-between",
                            gap: 8,
                            flexWrap: "wrap",
                            fontSize: 11.5,
                            color: "var(--text-muted)",
                          }}
                        >
                          <span>
                            {sig.signing_time ? `${t.verifySigTime}: ${sig.signing_time}` : ""}
                          </span>
                          <span style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                            {sig.byte_range_valid &&
                              sig.covers_whole_document === false &&
                              typeof sig.signed_revision_end === "number" && (
                                <button
                                  type="button"
                                  className="secondary-btn"
                                  data-tool="restore-signed-revision"
                                  style={{ height: 22, padding: "0 8px", fontSize: 11 }}
                                  onClick={async () => {
                                    const base = doc.file_name.replace(/\.pdf$/i, "");
                                    const out = await pdfApi.pickSavePdf(`${base}_signed_rev${idx + 1}.pdf`);
                                    if (!out) return;
                                    try {
                                      await pdfApi.restoreSignedRevision(
                                        doc.doc_id,
                                        sig.signed_revision_end!,
                                        out
                                      );
                                      onNotify(t.verifySigRestoredToast(out));
                                      onOpenRestoredFile?.(out);
                                      onClose();
                                    } catch (err) {
                                      onNotify(t.errGeneric(String(err)));
                                    }
                                  }}
                                >
                                  {t.verifySigRestoreBtn}
                                </button>
                              )}
                            {typeof sig.page_index === "number" && onJumpToPage && (
                              <button
                                type="button"
                                className="secondary-btn"
                                style={{ height: 22, padding: "0 8px", fontSize: 11 }}
                                onClick={() => {
                                  onJumpToPage(sig.page_index!);
                                  onClose();
                                }}
                              >
                                {t.verifySigPage(sig.page_index + 1)}
                              </button>
                            )}
                          </span>
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </>
          )}
        </div>

        <div className="modal-foot">
          {modal === "digital_sign" ? (
            <>
              <button type="button" className="secondary-btn" onClick={onClose}>
                {t.cancel}
              </button>
              <button
                type="button"
                className="primary-btn"
                data-tool="sign-submit"
                disabled={!canSign}
                onClick={() => void handleSignSubmit()}
              >
                {t.digSignSubmit}
              </button>
            </>
          ) : (
            <button type="button" className="primary-btn" onClick={onClose}>
              {t.close}
            </button>
          )}
        </div>
      </div>
    </div>
  );
};
