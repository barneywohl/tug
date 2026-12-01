import { useEffect, useRef, useState } from "react";
import { clusterApi, type ClusterClient, type ClusterView, type Capability, type ClusterSetup, type ClusterPeerSetup } from "./native";
import { clusterProtoBuildEnabled, estimatePerf } from "./clusterProto";
import { SlowLane, speedLine, tugSplitOn } from "./slow-lane";
import { api } from "../lib/api";
import "./cluster.css";
const gb = (n: number) => `${(n / 1024 ** 3).toFixed(1)} GB`;
const fileGb = (n: number) => `${(Math.max(0, n) / 1_000_000_000).toFixed(1)} GB`;
function duration(seconds: number): string {
  const count = Math.max(1, Math.ceil(seconds < 60 ? seconds : seconds / 60));
  return `${count} ${seconds < 60 ? "second" : "minute"}${count === 1 ? "" : "s"}`;
}
function SetupDetails({ setup, namedReady = false }: { setup: ClusterSetup | ClusterPeerSetup; namedReady?: boolean }) {
  const bytesDone = setup.phase === "streaming" ? Math.max(0, setup.bytesDone) : Math.min(Math.max(0, setup.bytesDone), Math.max(0, setup.totalBytes));
  const getting = setup.phase === "downloading" || setup.phase === "streaming";
  const downloaded = setup.source === "download" && setup.totalBytes > 0 && setup.bytesDone >= setup.totalBytes;
  const linkMbps = setup.linkMbps != null && setup.linkMbps > 0 ? setup.linkMbps : null;
  const estimate = setup.estimatedSeconds != null && setup.estimatedSeconds > 0 ? setup.estimatedSeconds : null;
  return <div className="cluster-setup-peer" data-phase={setup.phase}>
      <h3>{setup.phase === "streaming" ? `Sending model layers to ${setup.peerName}: ${fileGb(bytesDone)}` : getting ? `Getting the model on ${setup.peerName}: ${(bytesDone / 1_000_000_000).toFixed(1)} of ${fileGb(setup.totalBytes)}` : setup.phase === "measuring" ? "Checking the connection" : setup.phase === "checking" ? `Checking the model on ${setup.peerName}` : setup.phase === "loading" ? "Loading across paired computers" : namedReady ? setup.peerName : "Before you start"}</h3>
      {setup.phase === "streaming" ? <progress aria-label={`Model layers to ${setup.peerName}`} /> : getting && setup.totalBytes > 0 && <progress aria-label={`Model on ${setup.peerName}`} value={bytesDone} max={setup.totalBytes} />}
      {setup.phase === "ready" && <>
        {linkMbps && <p className="cluster-link-reading">{Math.round(linkMbps)} Mbps measured between computers</p>}
        <p>{setup.source === "local" ? `The model file passed its hash check on ${setup.peerName}.` : setup.source === "download" ? downloaded ? `Downloaded and checked on ${setup.peerName}.` : `${setup.peerName} needs a ${fileGb(setup.totalBytes)} download from Hugging Bay before the model can run.` : `${setup.peerName} cannot reach the download. This computer will send the needed model layers over the local link.`}</p>
        {!downloaded && (estimate ? setup.source === "download" ? <p>Download only: about {duration(estimate)}, based on a short speed check. File checking and model loading take extra time.</p> : <p>Setup estimate: about {duration(estimate)}{setup.source === "host" ? " for a full-model transfer; the needed layers may be smaller. Checking and loading add time." : " to load. Checking and loading can vary."} {setup.source === "host" ? "Transfer speed can vary." : ""}</p> : <p>Setup time is not measured yet.</p>)}
        {setup.source === "download" && !downloaded && <p>The app will try loading the model after the download and file check finish.</p>}
      </>}
      {setup.phase === "downloading" && <p>Source: Hugging Bay. Keep these apps open.</p>}
      {setup.phase === "streaming" && <p>The download is unreachable. Receiving from this computer over the local link. Keep these apps open.</p>}
      {setup.phase === "checking" && <p>Checking the model file against its expected hash.</p>}
      {setup.phase === "loading" && <p>Keep these apps open.</p>}
      {linkMbps && linkMbps < 500 && (setup.phase === "ready" || getting) && <p className="cluster-cable-tip">For a faster link, try Ethernet.</p>}
  </div>;
}
export function ClusterSetupProgress({ setup }: { setup: ClusterSetup | null | undefined }) {
  if (!setup || setup.phase === "running") return null;
  return <section className="cluster-setup" aria-label="Model setup" data-phase={setup.phase}>
    <div role="status" aria-live="polite" aria-atomic="true">
      {setup.participants?.length ? <>
        <h3>{setup.phase === "ready" ? "Before you start" : "Preparing the model files"}</h3>
        {setup.participants.map(peer => <SetupDetails key={peer.id} setup={peer} namedReady />)}
      </> : <SetupDetails setup={setup} />}
    </div>
  </section>;
}
export function clusterSetupReady(setup: ClusterSetup | null | undefined, modelId: string): boolean {
  return setup?.modelId === modelId && setup.phase === "ready" &&
    (!setup.participants?.length || setup.participants.every(peer => peer.phase === "ready"));
}
export function ClusterStartConfirmation({ model, setup, error, preparing = false, onStart, onRetry, onCancel, onContinueWithout, continueWithoutName }: {
  model: { id: string; name: string }; setup: ClusterSetup | null | undefined; error: string | null; preparing?: boolean;
  onStart: () => void; onRetry: () => void; onCancel: () => void;
  onContinueWithout?: () => void; continueWithoutName?: string | null;
}) {
  const ready = !preparing && clusterSetupReady(setup, model.id);
  const visibleSetup = setup?.modelId === model.id && (!preparing || setup.phase !== "ready") ? setup : null;
  return <div className="cluster-start-confirmation">
    <h2>Use paired computers for {model.name}</h2>
    <p>{preparing ? "Preparing the model files on paired computers." : "Check the setup, then start the model."}</p>
    {error ? <p role="alert">{error}</p> : <ClusterSetupProgress setup={visibleSetup} />}
    {!ready && !error && !preparing && <p role="status">Checking the model and connection before starting…</p>}
    <div className="cluster-model">
      {!preparing && (error ? <>
        <button className="qbtn" onClick={onRetry}>Retry</button>
        {onContinueWithout && continueWithoutName ? <button className="qbtn" onClick={onContinueWithout}>Continue without {continueWithoutName}</button> : null}
      </> : <button className="qbtn" disabled={!ready} onClick={onStart}>{setup?.source === "download" ? "Download and start" : "Start on paired computers"}</button>)}
      <button className="inline-link" onClick={onCancel}>Cancel</button>
    </div>
  </div>;
}
export function useCluster(client: ClusterClient = clusterApi) {
  const [view, setView] = useState<ClusterView | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true; let off: (() => void) | undefined;
    client.subscribe(v => { if (alive) setView(v); }).then(f => { if (alive) off = f; else f(); }).catch(e => { if (alive) setError(String(e)); });
    client.view().then(v => { if (alive) setView(v); }).catch(e => { if (alive) setError(e instanceof Error ? e.message : String(e)); });
    return () => { alive = false; off?.(); };
  }, [client]);
  return { view, setView, error, setError };
}
export function Computer({ name, cap, backend = cap?.backend, percent, layers }: { name: string; cap: Capability | null; backend?: string; percent?: number; layers?: number }) {
  return <article className="cluster-mac">
    <div className="cluster-mac-icon" aria-hidden="true">▱</div><h3>{name}</h3>
    <p>{cap ? `${cap.chip} · ${gb(cap.totalBytes)} RAM` : "Waiting for this computer"}</p>
    {cap?.cpuThreads != null && <p>{cap.cpuThreads} CPU threads</p>}
    {cap?.gpuName && <p>Detected GPU: {cap.gpuName}</p>}
    {cap?.unifiedMemory && <p>Apple Silicon unified memory is shared by the CPU and GPU.</p>}
    {cap?.gpuTotalBytes != null && <p>{gb(cap.gpuTotalBytes)} GPU memory{cap.gpuAvailableBytes != null ? ` · ${gb(cap.gpuAvailableBytes)} available` : ""}</p>}
    {cap && !cap.unifiedMemory && cap.gpuTotalBytes == null && <p>GPU memory is not detected for this runtime.</p>}
    {cap && <p>{cap.memoryKnown === false ? "Memory reading unavailable" : `${gb(cap.availableBytes)} available · ${gb(cap.budgetBytes)} for sharing`}</p>}
    {backend && <p>Uses {({metal: "Metal", cuda: "CUDA", vulkan: "Vulkan", directml: "DirectML", cpu: "CPU"} as Record<string, string>)[backend] ?? backend}</p>}
    {percent != null && <><strong>{percent}%</strong><span> planned · {layers} layers</span><meter aria-label={`${name} planned model share`} min={0} max={100} value={percent} /></>}
  </article>;
}
export function sharingFirewallMessage(os: string): string {
  if (os === "macos") return "If macOS asks, allow Local Network access so your computers can connect.";
  if (os === "windows") return "If Windows Security asks, allow Hugging Bay on private networks so paired computers can connect.";
  if (os === "linux") return "If your firewall blocks sharing, allow Hugging Bay from your local network.";
  return "If your system asks, allow Hugging Bay to connect on your local network.";
}
export function ClusterSettings({ onBack, onLoad, onChat, os = "unknown", client = clusterApi }: { onBack: () => void; onLoad?: (id: string) => void; onChat?: () => void; os?: string; client?: ClusterClient }) {
  const { view, setView, error, setError } = useCluster(client);
  const [busy, setBusy] = useState(false);
  const [models, setModels] = useState<Array<{ id: string; name: string }>>([]);
  const [model, setModel] = useState("");
  const [preparing, setPreparing] = useState(false);
  const [failedPreparation, setFailedPreparation] = useState<string | null>(null);
  const [manualAddress, setManualAddress] = useState("");
  const selectedRef = useRef("");
  const selectionTouched = useRef(false);
  async function chooseModel(id: string) {
    if (selectedRef.current !== id) setFailedPreparation(null);
    selectionTouched.current = true; selectedRef.current = id; setModel(id); setError(null);
    if (!id) { setPreparing(false); return; }
    setPreparing(true);
    try { const next = await client.prepareModel(id); if (selectedRef.current === id) { setView(next); setFailedPreparation(null); } }
    catch (e) { if (selectedRef.current === id) { setError(e instanceof Error ? e.message : String(e)); setFailedPreparation(id); } }
    finally { if (selectedRef.current === id) setPreparing(false); }
  }
  useEffect(() => {
    if (!selectionTouched.current && !model && view?.setup?.phase === "ready" && models.some(m => m.id === view.setup?.modelId)) {
      selectedRef.current = view.setup.modelId; setModel(view.setup.modelId);
    }
  }, [view?.setup, models, model]);
  useEffect(() => { if (view?.enabled) api.libraryGet().then(v => setModels(v.models.filter(m => m.checked && !m.scanFlagged && m.path.toLowerCase().endsWith(".gguf")))).catch(() => setModels([])); }, [view?.enabled]);
  async function act(action: () => Promise<ClusterView>) { setBusy(true); setError(null); try { setView(await action()); } catch (e) { setError(e instanceof Error ? e.message : String(e)); } finally { setBusy(false); } }
  const t = view?.topology;
  const paired = view?.peers.filter(p => p.paired && p.online) ?? [];
  const peer = paired.find(p => p.id === t?.peerId) ?? paired[0];
  const topologyComputers = t?.participants?.length ? t.participants.map(node => ({
    ...node, capability: node.local ? view?.local ?? null : view?.peers.find(p => p.id === node.id)?.capability ?? null,
    linkMbps: node.local ? null : view?.peers.find(p => p.id === node.id)?.linkMbps ?? null,
  })) : [
    {id: "local", name: "This computer", local: true, layers: t?.localLayers, backend: view?.local.backend, capability: view?.local ?? null, linkMbps: null},
    ...(view?.sharingWith ? [] : t ? [{id: peer?.id ?? "peer", name: peer?.name ?? "Other computer", local: false, layers: t.peerLayers, backend: peer?.capability?.backend, capability: peer?.capability ?? null, linkMbps: peer?.linkMbps ?? null}] : paired.map(p => ({id: p.id, name: p.name, local: false, layers: undefined, backend: p.capability?.backend, capability: p.capability, linkMbps: p.linkMbps}))),
  ];
  return <div className={`page cluster-page${view?.sharingWith ? " cluster-worker" : ""}`}>
    <button className="back" onClick={onBack}>Back to Settings</button>
    <h1>Computer sharing</h1><p className="hero">Make room for a model with another computer nearby.</p>
    <div className="rows cluster-toggle-row"><label className="row cluster-toggle"><span className="lab">Use my other computers<span className="subl">Only paired computers can share memory.</span></span>
      <input type="checkbox" role="switch" aria-label="Use my other computers" checked={view?.enabled ?? false} disabled={busy || !view} onChange={e => void act(() => client.enable(e.target.checked))} />
    </label></div>
    <p className="cluster-muted">{sharingFirewallMessage(os)}</p>
    {error && <p className="cluster-message" role="alert">{error}</p>}
    {view?.notice && <p className="cluster-message" role="status">{view.notice}</p>}
    {!paired.length && view?.local && <Computer name="This computer" cap={view.local} />}
    {!view?.enabled && <section className="cluster-empty"><div aria-hidden="true">▱ + ▱</div><h2>A little more room</h2><p>Turn this on in Hugging Bay on each computer.<br />Keep the apps open on the same Wi-Fi or Ethernet network.</p></section>}
    {view?.enabled && <>
      <div className="settings-toolbar cluster-heading"><h2>{paired.length ? "Connected computers" : "Nearby computers"}</h2><button className="qbtn" disabled={busy} onClick={() => void act(() => client.enable(false))}>Stop sharing</button></div>
      {view.sharingWith && <div className="cluster-sharing" role="status"><p>This computer is sharing its memory with {view.sharingWith}.</p><p>Keep this app open while the other computer uses its memory.</p></div>}
      {view.pairing && <section className="cluster-pair" aria-label="Compare pairing codes">
        <span className="cluster-eyebrow">ADD A COMPUTER</span><h2>Connect to {view.pairing.name}</h2>
        <p className="cluster-code" aria-label={`Pairing code ${view.pairing.code}`}>{view.pairing.code.slice(0, 3)} {view.pairing.code.slice(3)}</p>
        <p>Compare this code on both computers, then choose Codes match on each.</p><p className="cluster-muted">Expires in {view.pairing.secondsLeft} seconds</p>
        <div className="cluster-actions"><button className="qbtn" disabled={busy || view.pairing.approved} onClick={() => void act(() => client.confirm())}>{view.pairing.approved ? "Waiting for the other computer" : "Codes match"}</button><button className="inline-link" disabled={busy} onClick={() => void act(() => client.cancel())}>Cancel</button></div>
      </section>}
      {!view.peers.length && !view.pairing && <p className="cluster-empty">Looking for nearby computers…<br />Open The Hugging Bay on the other computer and turn on Use my other computers.</p>}
      {view.enabled && !view.pairing && <div className="cluster-manual"><label className="cluster-label" htmlFor="cluster-manual-address">Add by address</label><div className="cluster-actions"><input id="cluster-manual-address" className="cluster-input" placeholder="Private IP address" value={manualAddress} disabled={busy} onChange={e => setManualAddress(e.target.value)} /><button className="qbtn" disabled={busy || !manualAddress.trim()} onClick={() => void act(() => client.connectManual(manualAddress.trim()))}>Connect</button></div><p className="cluster-muted">Private network only. Port 39283 is used when you omit it.</p></div>}
      {view.peers.filter(p => (!p.paired || !p.online) && !(view.pairing && !p.paired)).map(p => <div className="row" key={p.id}><span className="lab">{p.name}<span className="subl">{p.online ? "On this network" : "Offline"}</span></span>{p.paired ? <button className="inline-link" disabled={busy} onClick={() => void act(() => client.forget(p.id))}>Forget computer</button> : <button className="qbtn" disabled={busy || !p.online || !!view.pairing} onClick={() => void act(() => client.pair(p.id))}>Add this computer</button>}</div>)}
      {!!paired.length && <>
        {t?.state === "running" && onChat && !view.sharingWith ? <div className="cluster-model"><button className="qbtn" onClick={onChat}>Back to chat</button></div> : onLoad && !view.sharingWith && <div className="cluster-model"><label htmlFor="cluster-model">Choose a model from your Library</label><select id="cluster-model" value={model} disabled={busy || preparing} onChange={e => void chooseModel(e.target.value)}><option value="">Choose a model</option>{models.map(m => <option key={m.id} value={m.id}>{m.name}</option>)}</select>{!models.length && <p className="cluster-muted">Add a checked GGUF to your Library first.</p>}</div>}
        <ClusterSetupProgress setup={t?.state === "running" || (model && view.setup?.modelId !== model) ? null : view.setup} />
        {onLoad && !view.sharingWith && t?.state !== "running" && <div className="cluster-model cluster-start">{failedPreparation === model && model && <button className="qbtn" disabled={busy || preparing} onClick={() => void chooseModel(model)}>Check again</button>}<button className="qbtn" disabled={!model || busy || preparing || failedPreparation === model || !clusterSetupReady(view.setup, model)} onClick={() => onLoad(model)}>{preparing ? "Checking setup…" : "Review model setup"}</button></div>}
        <p className="cluster-muted">{view.sharingWith && !t?.participants?.length ? `This computer’s contribution is shown below. See the full model plan on ${view.sharingWith}.` : `${topologyComputers.length} computers${t ? " in this model plan" : " online"}. Starting uses this computer and every paired computer now online.`}</p>
        <div className="cluster-topology cluster-topology-many" aria-label="Computer topology">{topologyComputers.map(node => <div key={node.id}>
          <Computer name={node.local ? "This computer" : node.name} cap={node.capability} backend={node.backend} percent={t && t.layers > 0 && node.layers != null ? Math.round(node.layers / t.layers * 100) : undefined} layers={node.layers} />
          {!node.local && <p className="cluster-muted cluster-node-link">{view?.peers.find(p => p.id === node.id)?.linkLabel ?? (node.linkMbps != null ? `${Math.round(node.linkMbps)} Mbps measured` : "Link speed not measured")} · Encrypted connection</p>}
        </div>)}</div>
        {t && <p className="cluster-muted">{t.model} · {t.layers} layers · {t.state === "running" ? "Running across paired computers" : t.state === "singleMac" ? "Using this computer" : t.state === "needsSmallerModel" ? "Choose a smaller model" : "Memory plan"}. Placement is planned by free memory and fitted by the model engine.</p>}
        <div className="cluster-speed"><span>Expected tokens/s</span><strong>{tugSplitOn() ? speedLine(view) : (() => {
          const measured = view?.perf?.measuredGenTokS;
          if (measured != null && measured > 0) return `About ${Math.round(measured)} measured on the last shared run`;
          const link = paired.map(p => p.linkMbps).filter((n): n is number => n != null && n > 0);
          const minLink = link.length ? Math.min(...link) : null;
          const bytes = view?.setup?.totalBytes;
          if (minLink && bytes && bytes > 0) {
            const est = estimatePerf(minLink, bytes / 1024 ** 3, paired.length + 1);
            if (est.ok) return `About ${est.expectedGenTokS} estimated`;
          }
          return "Not measured yet";
        })()}</strong></div>
        {tugSplitOn() && <SlowLane view={view} busy={busy} onStop={client.stopSplit ? () => void act(() => client.stopSplit!()) : undefined} />}
        <p className="cluster-muted">Sharing can help a model fit. Speed depends on the model and connection.</p>
        {paired.map(p => <button className="inline-link cluster-forget" key={p.id} disabled={busy} onClick={() => void act(() => client.forget(p.id))}>Forget {p.name}</button>)}
        {!view.sharingWith && <p className="cluster-muted">Choose which computer does which task in Settings, under Your computers.</p>}
      </>}
    </>}
  </div>;
}
export function SharingIndicator({ client = clusterApi }: { client?: ClusterClient } = {}) {
  const { view, setView, error, setError } = useCluster(client);
  if (!view?.sharingWith) return null;
  return <aside className="cluster-indicator" role="status"><span>This computer is sharing its memory with {view.sharingWith}.</span><button className="inline-link" onClick={() => { void client.enable(false).then(setView).catch(e => setError(String(e))); }}>Stop sharing</button>{error && <span role="alert">{error}</span>}</aside>;
}
export function ClusterSettingsLink({ onOpen, label = "Computer sharing" }: { onOpen: () => void; label?: string }) {
  if (!clusterProtoBuildEnabled()) return null;
  return <button className="row" onClick={onOpen}><span className="lab">{label}<span className="subl">Share memory with a nearby computer</span></span><span className="val">›</span></button>;
}
