import { isLicenseUnknown, licenseLine, scanLines } from "./labels";

/** Scan flag + mechanism (status slot) and the licence line, each on its own line. */
export function FileLabels({ licenseLabel, scanFlagged }: { licenseLabel?: string | null; scanFlagged?: boolean | null }) {
  return (
    <>
      {scanLines(scanFlagged).map((l) => (
        <p key={l.kind} className={`label-line label-${l.kind}`}>
          {l.text}
        </p>
      ))}
      <LicenseLine licenseLabel={licenseLabel} />
    </>
  );
}

/** Only the scan-flag status lines (for rows whose status slot the flag takes). */
export function ScanFlagLines({ scanFlagged }: { scanFlagged?: boolean | null }) {
  return (
    <>
      {scanLines(scanFlagged).map((l) => (
        <p key={l.kind} className={`label-line label-${l.kind}`}>
          {l.text}
        </p>
      ))}
    </>
  );
}

/** Only the licence line. */
export function LicenseLine({ licenseLabel }: { licenseLabel?: string | null }) {
  const license = licenseLine(licenseLabel);
  return <span className={`model-chip license-chip${isLicenseUnknown(license) ? " license-unknown" : ""}`}>{license}</span>;
}
