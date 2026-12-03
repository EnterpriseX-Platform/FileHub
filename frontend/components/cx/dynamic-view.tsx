"use client";

import * as React from "react";
import Link from "next/link";

import { api, bytes, when, type FileRow } from "@/lib/fh";
import { Btn, I, Note } from "./ui";

/// Labels of the built-in dynamic-folder levels.
export const DYN_BUILT_IN = [
  { value: "_year", label: "Fiscal year" }, { value: "_org", label: "Agency" }, { value: "_system", label: "Source system" },
  { value: "_stage", label: "Stage" }, { value: "_screen", label: "Screen" },
];

type Group = { value: string; label: string; files: number };
type Res = { levels: string[]; level?: string; groups?: Group[]; files?: FileRow[]; total?: number };

/// Dynamic folders: the basket's files grouped level by level by their values
/// (Settings › Fields › Dynamic folders). Nothing is moved; the tree is built on the fly.
export function DynamicView({ basketId, levelLabel }: { basketId: string; levelLabel: (k: string) => string }) {
  const [path, setPath] = React.useState<{ value: string; label: string }[]>([]);
  const [res, setRes] = React.useState<Res | null>(null);
  const [err, setErr] = React.useState<string | null>(null);
  const [page, setPage] = React.useState(0);
  const size = 50;
  React.useEffect(() => {
    setRes(null); setErr(null);
    const p = new URLSearchParams({ path: JSON.stringify(path.map((x) => x.value)), limit: String(size), offset: String(page * size) });
    api<Res>(`/baskets/${encodeURIComponent(basketId)}/dynamic?${p}`).then(setRes).catch((e) => setErr((e as Error).message));
  }, [basketId, path, page]);
  const go = (n: number) => { setPath((p) => p.slice(0, n)); setPage(0); };
  return (
    <div className="cx-card">
      <div className="cx-crumbs" style={{ padding: "12px 16px 0" }}>
        <button type="button" className="cx-linkbtn" onClick={() => go(0)}>All files</button>
        {path.map((x, i) => (
          <React.Fragment key={i}><I.chevronRight size={12} />
            <button type="button" className="cx-linkbtn" onClick={() => go(i + 1)}>{x.label}</button></React.Fragment>
        ))}
      </div>
      {err && <Note kind="error">{err}</Note>}
      {!res && !err && <div className="cx-card-b"><span className="cx-skel" style={{ width: "40%" }} /></div>}
      {res?.groups && (
        <div className="cx-table-scroll">
          <table className="cx-table">
            <thead><tr><th>{levelLabel(res.level ?? "")}</th><th style={{ width: 120, textAlign: "right" }}>Files</th></tr></thead>
            <tbody>
              {res.groups.length === 0 && <tr><td colSpan={2} className="cx-sub">No files</td></tr>}
              {res.groups.map((g) => (
                <tr key={g.value} className="cx-row-link" onClick={() => { setPath((p) => [...p, { value: g.value, label: g.label }]); setPage(0); }}>
                  <td className="cx-name"><span className="cx-fname"><I.folder size={16} /> {g.label}</span></td>
                  <td className="cx-num" style={{ textAlign: "right" }}>{g.files}</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      {res?.files && (
        <>
          <div className="cx-table-scroll">
            <table className="cx-table">
              <thead><tr><th>Name</th><th>Owner</th><th>Modified</th><th style={{ textAlign: "right" }}>Size</th></tr></thead>
              <tbody>
                {res.files.length === 0 && <tr><td colSpan={4} className="cx-sub">No files</td></tr>}
                {res.files.map((f) => (
                  <tr key={f.id}>
                    <td className="cx-name"><Link className="cx-fname" href={`/f/${f.id}`}>{f.name}</Link></td>
                    <td>{f.owner}</td><td className="cx-num">{when(f.modified_at)}</td>
                    <td className="cx-num" style={{ textAlign: "right" }}>{bytes(f.size_bytes)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
          {(res.total ?? 0) > size && (
            <div className="cx-savebar">
              <span className="cx-sub cx-num">{page * size + 1}–{Math.min((page + 1) * size, res.total ?? 0)} of {res.total}</span>
              <Btn kind="ghost" md disabled={page === 0} onClick={() => setPage((p) => p - 1)}>Previous</Btn>
              <Btn kind="ghost" md disabled={(page + 1) * size >= (res.total ?? 0)} onClick={() => setPage((p) => p + 1)}>Next</Btn>
            </div>
          )}
        </>
      )}
    </div>
  );
}
