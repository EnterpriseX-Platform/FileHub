"use client";

import * as React from "react";

import { api, useApi, when } from "@/lib/fh";
import { useNav } from "./shell";
import { Btn, Check, Confirm, Dropdown, Empty, I, Modal, Note, OverflowMenu, SkeletonRows, Tag, TextField, Toggle, useToast } from "./ui";

type Connector = {
  id: string; name: string; kind: string; enabled: boolean; read_only: boolean; trust_callers: boolean; token_hint: string | null;
  path_prefixes: string[]; system_id: string | null; org_id: string | null; role: string;
  calls: number; last_used_at: string | null; created_at: string;
};

const ROLE_OPTS = [{ value: "editor", label: "Editor" }, { value: "viewer", label: "Viewer" }];

/// Admin → Connectors: the outside apps still calling the old /FileService API.
export function AdminConnectors() {
  const nav = useNav();
  const toast = useToast();
  const { data: rows, err, reload } = useApi<Connector[]>("/admin/connectors");
  const [edit, setEdit] = React.useState<Connector | "new" | null>(null);
  const [del, setDel] = React.useState<Connector | null>(null);
  const basket = (id: string | null) => (id ? nav.baskets.find((b) => b.id === id)?.name ?? id : "");
  const toggle = async (c: Connector) => {
    try { await api(`/admin/connectors/${c.id}`, { method: "PATCH", json: { enabled: !c.enabled } }); reload(); }
    catch (e) { toast({ text: (e as Error).message, error: true }); }
  };
  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
      <IamxConnector />
      <div className="cx-toolbar"><b style={{ padding: "0 16px", alignSelf: "center" }}>FileService apps</b><span className="cx-spacer" /><Btn kind="primary" onClick={() => setEdit("new")}>Add connector</Btn></div>
      {err && <Note kind="error">{err}</Note>}
      <div className="cx-table-scroll">
        <table className="cx-table">
          <thead><tr><th>Name</th><th className="cx-hide-md">Basket</th><th className="cx-hide-sm">Path prefixes</th><th className="cx-hide-sm cx-hide-md">Token</th><th className="cx-hide-sm cx-hide-md cx-right">Calls</th><th className="cx-hide-sm cx-hide-md">Last used</th><th>Status</th><th /></tr></thead>
          {rows == null ? <tbody><SkeletonRows cols={8} /></tbody> : (
            <tbody>
              {rows.map((c) => (
                <tr key={c.id}>
                  <td className="cx-name">{c.name}</td>
                  <td className="cx-hide-md">{basket(c.system_id)}</td>
                  <td className="cx-hide-sm" style={{ fontFamily: "var(--cx-mono)" }}>{c.path_prefixes.map((p) => `/${p}`).join("  ")}</td>
                  <td className="cx-hide-sm cx-hide-md cx-num" style={{ fontFamily: "var(--cx-mono)" }}>{c.token_hint ? `…${c.token_hint}` : ""}</td>
                  <td className="cx-hide-sm cx-hide-md cx-right cx-num">{c.calls.toLocaleString()}</td>
                  <td className="cx-hide-sm cx-hide-md cx-num">{when(c.last_used_at) || "Never"}</td>
                  <td>{c.enabled ? (c.read_only ? <Tag color="blue">Read only</Tag> : <Tag color="green">On</Tag>) : <Tag color="gray">Off</Tag>}{c.enabled && c.trust_callers && <> <Tag color="red">No token needed</Tag></>}</td>
                  <td className="cx-right" style={{ width: 48 }}>
                    <OverflowMenu label={`Actions for ${c.name}`} items={[
                      { label: "Edit", onClick: () => setEdit(c) },
                      { label: c.enabled ? "Turn off" : "Turn on", onClick: () => toggle(c) },
                      "sep",
                      { label: "Delete", danger: true, onClick: () => setDel(c) },
                    ]} />
                  </td>
                </tr>
              ))}
            </tbody>
          )}
        </table>
        {rows && rows.length === 0 && <Empty icon={<I.share size={20} />}>No connectors</Empty>}
      </div>
      {edit && <ConnectorModal c={edit === "new" ? null : edit} onClose={() => setEdit(null)} onSaved={() => { setEdit(null); reload(); }} />}
      {del && <Confirm title={`Delete ${del.name}?`} danger action="Delete" body="Calls with its token are refused at once."
        onClose={() => setDel(null)} onConfirm={async () => {
          try { await api(`/admin/connectors/${del.id}`, { method: "DELETE" }); toast({ text: `${del.name} deleted.` }); }
          catch (e) { toast({ text: (e as Error).message, error: true }); }
          setDel(null); reload();
        }} />}
      <ConnectorCalls names={(rows ?? []).map((c) => c.name)} />
    </div>
  );
}

type Call = { at: string; connector: string | null; method: string; path: string; status: number; page: string | null; client_ip: string | null; ms: number | null };

/// Every call on the connector routes, reads included — which system called what.
function ConnectorCalls({ names }: { names: string[] }) {
  const PAGE = 50;
  const [who, setWho] = React.useState("");
  const [page, setPage] = React.useState(0);
  const [rows, setRows] = React.useState<Call[] | null>(null);
  React.useEffect(() => {
    setRows(null);
    const p = new URLSearchParams({ limit: String(PAGE), offset: String(page * PAGE) });
    if (who) p.set("connector", who);
    api<Call[]>(`/admin/connector-calls?${p}`).then(setRows).catch(() => setRows([]));
  }, [who, page]);
  return (
    <div style={{ display: "flex", flexDirection: "column" }}>
      <div className="cx-toolbar">
        <b style={{ padding: "0 16px", alignSelf: "center" }}>Calls</b><span className="cx-spacer" />
        <Dropdown value={who} placeholder="All connectors" renderValue={who || undefined}
          options={[{ value: "", label: "All connectors" }, ...names.map((n) => ({ value: n, label: n }))]} onChange={(v) => { setWho(v); setPage(0); }} />
      </div>
      <div className="cx-table-scroll"><table className="cx-table">
        <thead><tr><th>When</th><th>Connector</th><th>Call</th><th className="cx-right">Result</th><th className="cx-hide-sm">Page</th><th className="cx-hide-sm cx-hide-md cx-right">Time</th></tr></thead>
        <tbody>
          {rows == null ? <SkeletonRows cols={4} /> : rows.map((r, i) => (
            <tr key={i}>
              <td className="cx-num">{when(r.at)}</td>
              <td>{r.connector ?? <span className="cx-helper">Unknown</span>}</td>
              <td className="cx-name" title={r.path}><span className="cx-num">{r.method}</span> {r.path}</td>
              <td className="cx-right cx-num">{r.status}</td>
              <td className="cx-hide-sm">{r.page ?? ""}</td>
              <td className="cx-hide-sm cx-hide-md cx-right cx-num">{r.ms != null ? `${r.ms} ms` : ""}</td>
            </tr>
          ))}
        </tbody>
      </table></div>
      {rows && rows.length === 0 && <Empty icon={<I.share size={20} />}>No calls yet</Empty>}
      <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, padding: 8 }}>
        <Btn kind="ghost" disabled={page === 0} onClick={() => setPage((p) => p - 1)}>Newer</Btn>
        <Btn kind="ghost" disabled={!rows || rows.length < PAGE} onClick={() => setPage((p) => p + 1)}>Older</Btn>
      </div>
    </div>
  );
}

function ConnectorModal({ c, onClose, onSaved }: { c: Connector | null; onClose: () => void; onSaved: () => void }) {
  const nav = useNav();
  const toast = useToast();
  const [name, setName] = React.useState(c?.name ?? "");
  const [sys, setSys] = React.useState(c?.system_id ?? "");
  const [prefixes, setPrefixes] = React.useState((c?.path_prefixes ?? []).join(", "));
  const [role, setRole] = React.useState(c?.role ?? "editor");
  const [readOnly, setReadOnly] = React.useState(c?.read_only ?? false);
  const [trust, setTrust] = React.useState(c?.trust_callers ?? false);
  const [token, setToken] = React.useState("");
  const [made, setMade] = React.useState<string | null>(null);
  const [err, setErr] = React.useState<string | null>(null);
  const [busy, setBusy] = React.useState(false);

  const save = async () => {
    setErr(null); setBusy(true);
    const json = {
      name: name.trim(), system_id: sys, role, read_only: readOnly, trust_callers: trust,
      path_prefixes: prefixes.split(/[,\s]+/).map((p) => p.replace(/^\/+|\/+$/g, "").trim()).filter(Boolean),
      // A token just generated here is already saved; only a token typed in this box replaces it.
      ...(token.trim() && !made ? { token: token.trim() } : {}),
    };
    try {
      await api(c ? `/admin/connectors/${c.id}` : "/admin/connectors", { method: c ? "PATCH" : "POST", json });
      toast({ text: c ? "Connector saved." : `${json.name} added.` }); onSaved();
    } catch (e) { setErr((e as Error).message); }
    setBusy(false);
  };
  const newToken = async () => {
    if (!c) return;
    try { const r = await api<{ token: string }>(`/admin/connectors/${c.id}/token`, { method: "POST" }); setMade(r.token); setToken(""); }
    catch (e) { setErr((e as Error).message); }
  };

  return (
    <Modal title={c ? c.name : "Add connector"} onClose={onClose} footer={<>
      <Btn kind="secondary" onClick={onClose}>Cancel</Btn>
      <Btn kind="primary" disabled={!name.trim() || busy} onClick={save}>{c ? "Save" : "Add"}</Btn>
    </>}>
      <div className="cx-form-grid">
        <TextField label="Name" value={name} onChange={(e) => setName(e.target.value)} />
        <Dropdown label="Basket" value={sys} placeholder="Choose a basket" searchable
          options={nav.baskets.map((b) => ({ value: b.id, label: b.name, hint: b.bucket }))} onChange={setSys} />
        <TextField label="Path prefixes" placeholder="hr-portal, e-sign" value={prefixes} onChange={(e) => setPrefixes(e.target.value)} />
        <Dropdown label="Acts as" value={role} options={ROLE_OPTS} onChange={setRole} />
        <TextField label={c?.token_hint ? `Token (now …${c.token_hint})` : "Token"} type="password" autoComplete="new-password"
          name="connector-fixed-token" data-lpignore="true" data-1p-ignore="true" disabled={!!made}
          value={token} onChange={(e) => setToken(e.target.value)} />
      </div>
      <div style={{ marginTop: 12, display: "flex", gap: 16, alignItems: "center", flexWrap: "wrap" }}>
        <Check label="Read only" checked={readOnly} onChange={setReadOnly} />
        <Check label="Accept callers without a registered token (inside the cluster, or a token signed by the legacy issuer)" checked={trust} onChange={setTrust} />
        {c && <Btn kind="tertiary" onClick={newToken}>Generate new token</Btn>}
      </div>
      {made && (
        <Note kind="success">
          <div style={{ display: "flex", flexDirection: "column", gap: 6, flex: 1 }}>
            <div>Copy the token now. It won&apos;t be shown again.</div>
            <div style={{ fontFamily: "var(--cx-mono)", overflowWrap: "anywhere" }}>{made}</div>
            <div><Btn kind="tertiary" onClick={async () => { try { await navigator.clipboard.writeText(made); toast({ text: "Copied." }); } catch { toast({ text: "Copy didn't work here. Select the text and copy it.", error: true }); } }}>Copy</Btn></div>
          </div>
        </Note>
      )}
      {err && <Note kind="error">{err}</Note>}
    </Modal>
  );
}

type IamxSettings = {
  enabled: boolean; issuer: string; jwks_url: string; allowed_clients: string[]; admin_roles: string[];
  trust_gateway: boolean; permissions_url: string; console_roles: string[]; gateway_auth_url?: string;
};

const list = (v: string) => v.split(/[,\s]+/).map((x) => x.trim()).filter(Boolean);

/// IAMX: people signed in to the portal use FileHub with the same sign-in, and get
/// access by their IAMX agency, roles and the agencies they are responsible for.
function IamxConnector() {
  const toast = useToast();
  const { data, reload } = useApi<{ saved: boolean; settings: IamxSettings; people?: number }>("/admin/iamx-connector");
  const [f, setF] = React.useState<IamxSettings | null>(null);
  const [clients, setClients] = React.useState("");
  const [admins, setAdmins] = React.useState("");
  const [consoleRoles, setConsoleRoles] = React.useState("");
  const [err, setErr] = React.useState<string | null>(null);
  const [test, setTest] = React.useState<{ ok: boolean; message: string } | null>(null);
  const [busy, setBusy] = React.useState(false);
  React.useEffect(() => {
    if (!data) return;
    setF(data.settings); setClients(data.settings.allowed_clients.join(", ")); setAdmins(data.settings.admin_roles.join(", ")); setConsoleRoles((data.settings.console_roles ?? []).join(", "));
  }, [data]);
  if (!f) return null;
  const set = (k: Partial<IamxSettings>) => setF({ ...f, ...k });
  const save = async () => {
    setErr(null); setBusy(true);
    try {
      await api("/admin/iamx-connector", { method: "PUT", json: { ...f, allowed_clients: list(clients), admin_roles: list(admins), console_roles: list(consoleRoles) } });
      toast({ text: "IAMX connector saved." }); reload();
    } catch (e) { setErr((e as Error).message); }
    setBusy(false);
  };
  const check = async () => {
    setTest(null);
    try { setTest(await api<{ ok: boolean; message: string }>("/admin/iamx-connector/test", { method: "POST" })); }
    catch (e) { setTest({ ok: false, message: (e as Error).message }); }
  };
  return (
    <div className="cx-card" style={{ display: "flex", flexDirection: "column", gap: 12, padding: 16 }}>
      <div style={{ display: "flex", alignItems: "center", gap: 12 }}>
        <b>IAMX</b>
        {f.enabled ? <Tag color="green">On</Tag> : <Tag color="gray">Off</Tag>}
        {data && !data.saved && <Tag color="blue">From environment</Tag>}
        {data?.people != null && <span className="cx-helper">{data.people.toLocaleString()} people signed in through IAMX</span>}
        <span className="cx-spacer" />
        <Toggle label="On" on={f.enabled} onChange={(v) => set({ enabled: v })} />
      </div>
      <div className="cx-form-grid">
        <TextField label="Issuer" placeholder="https://…/idp/realms/<realm>" value={f.issuer} onChange={(e) => set({ issuer: e.target.value })} />
        <TextField label="Keys address (JWKS)" placeholder="…/protocol/openid-connect/certs" value={f.jwks_url} onChange={(e) => set({ jwks_url: e.target.value })} />
        <TextField label="Clients allowed" placeholder="portal-gateway, reports" value={clients} onChange={(e) => setClients(e.target.value)} />
        <TextField label="IAMX roles that are FileHub admins" placeholder="SUPER_ADMIN" value={admins} onChange={(e) => setAdmins(e.target.value)} />
        <TextField label="IAMX roles that may open the console" placeholder="Everyone signed in" value={consoleRoles} onChange={(e) => setConsoleRoles(e.target.value)} />
        <TextField label="Gateway sign-in check" placeholder="…/oauth2/auth" value={f.gateway_auth_url ?? ""} onChange={(e) => set({ gateway_auth_url: e.target.value })} />
        <TextField label="Data access address" placeholder="…/iamx/api/me/permissions" value={f.permissions_url} onChange={(e) => set({ permissions_url: e.target.value })} />
      </div>
      <Check label="Sign in people coming through the portal gateway" checked={f.trust_gateway} onChange={(v) => set({ trust_gateway: v })} />
      {test && <Note kind={test.ok ? "success" : "error"}>{test.message}</Note>}
      {err && <Note kind="error">{err}</Note>}
      <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
        <Btn kind="tertiary" onClick={check}>Test connection</Btn>
        <Btn kind="primary" disabled={busy} onClick={save}>Save</Btn>
      </div>
    </div>
  );
}
