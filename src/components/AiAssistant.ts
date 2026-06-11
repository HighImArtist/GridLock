// Claude AI panel — Phase 4 API Vault. The user's BYO Anthropic key is stored
// in the Windows Credential Manager via Rust (`vault_set_key`); chat goes
// through the blind `ai_chat` proxy so the key never reaches this frontend.
import type { PanelComponent, VaultStatus, AiChatResult } from '../types';
import { invoke } from '../ipc';
import { addAudit } from '../ui/audit';

const TEMPLATE = `
  <div class="page-header">
    <div class="page-title">Claude AI</div>
    <div class="page-sub">Built-in assistant — bring your own Anthropic API key</div>
  </div>

  <div class="card" style="margin-bottom:16px">
    <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:8px">
      <div class="card-title" style="margin:0">API Key Vault</div>
      <span class="sec-badge badge-neutral" id="ai-vault-badge">—</span>
    </div>
    <div style="font-size:12px;color:var(--text2);line-height:1.6">
      Your key is stored in the <b>Windows Credential Manager</b> (DPAPI-encrypted,
      per-user) — never in a file, never in this page. All requests are proxied
      through the Rust backend; the key never enters the web view.
    </div>
    <div class="btn-row" style="margin-top:12px;display:flex;gap:8px;align-items:center">
      <input type="password" id="ai-key-input" placeholder="sk-ant-…"
             autocomplete="off" spellcheck="false"
             style="flex:1;min-width:0;background:var(--bg2,#15151a);border:1px solid var(--border,#2a2a32);border-radius:6px;color:var(--text1);font-size:12px;padding:8px 10px">
      <button class="btn btn-success" id="ai-key-save">Save to Vault</button>
      <button class="btn btn-danger" id="ai-key-del" style="display:none">Remove</button>
    </div>
    <div id="ai-vault-msg" style="font-size:12px;color:var(--text3);margin-top:8px"></div>
  </div>

  <div class="card">
    <div class="card-title">Assistant</div>
    <div id="ai-chat-log" style="max-height:380px;overflow-y:auto;display:flex;flex-direction:column;gap:10px;padding:4px 0"></div>
    <div style="display:flex;gap:8px;margin-top:12px">
      <textarea id="ai-input" rows="2" placeholder="Ask about performance, security, processes…"
        style="flex:1;resize:vertical;background:var(--bg2,#15151a);border:1px solid var(--border,#2a2a32);border-radius:6px;color:var(--text1);font-size:13px;padding:8px 10px"></textarea>
      <button class="btn btn-success" id="ai-send" style="align-self:flex-end">Send</button>
    </div>
  </div>
`;

const esc = (s: string) =>
  s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;').replace(/"/g, '&quot;');

interface ChatMsg {
  role: 'user' | 'assistant';
  content: string;
}

export function create(): PanelComponent {
  const history: ChatMsg[] = [];
  let hasKey = false;
  let busy = false;

  const el = (id: string) => document.getElementById(id);

  function paintVault(s: VaultStatus | undefined, msg = '') {
    hasKey = s?.present ?? false;
    const badge = el('ai-vault-badge');
    if (badge) {
      badge.textContent = hasKey ? `STORED · ${s?.hint ?? ''}` : 'NO KEY';
      badge.className = `sec-badge ${hasKey ? 'badge-ok' : 'badge-neutral'}`;
    }
    const delBtn = el('ai-key-del') as HTMLButtonElement | null;
    if (delBtn) delBtn.style.display = hasKey ? '' : 'none';
    const m = el('ai-vault-msg');
    if (m) {
      m.textContent = msg || (s?.error ?? '');
      m.style.color = s?.ok === false ? 'var(--red)' : 'var(--text3)';
    }
  }

  async function saveKey() {
    const input = el('ai-key-input') as HTMLInputElement | null;
    const key = input?.value.trim() ?? '';
    if (!key) return;
    const r = await invoke<VaultStatus>('vault_set_key', { key });
    if (r?.ok && input) input.value = '';
    paintVault(r, r?.ok ? 'Key saved to the Windows Credential Manager.' : '');
    if (r?.ok) addAudit('API VAULT', 'Anthropic key stored in Credential Manager', 'ok');
  }

  async function deleteKey() {
    const r = await invoke<VaultStatus>('vault_delete_key');
    paintVault(r, r?.ok ? 'Key removed from the vault.' : '');
    if (r?.ok) addAudit('API VAULT', 'Anthropic key removed from Credential Manager', 'info');
  }

  function renderChat(pending = false) {
    const log = el('ai-chat-log');
    if (!log) return;
    if (!history.length && !pending) {
      log.innerHTML = `<div style="font-size:12px;color:var(--text3);padding:8px 0">${
        hasKey ? 'Ask anything — powered by Claude through the secure Rust proxy.'
               : 'Add your Anthropic API key above to start chatting.'}</div>`;
      return;
    }
    log.innerHTML =
      history
        .map(
          (m) => `
      <div style="align-self:${m.role === 'user' ? 'flex-end' : 'flex-start'};max-width:85%;
                  background:${m.role === 'user' ? 'var(--accent,#ff2740)' : 'var(--bg2,#15151a)'};
                  color:${m.role === 'user' ? '#fff' : 'var(--text1)'};
                  border:1px solid var(--border,#2a2a32);border-radius:8px;
                  padding:8px 12px;font-size:13px;line-height:1.55;white-space:pre-wrap;word-break:break-word">${esc(m.content)}</div>`,
        )
        .join('') +
      (pending
        ? `<div style="align-self:flex-start;font-size:12px;color:var(--text3);padding:4px 2px">Claude is thinking…</div>`
        : '');
    log.scrollTop = log.scrollHeight;
  }

  async function send() {
    if (busy) return;
    const input = el('ai-input') as HTMLTextAreaElement | null;
    const text = input?.value.trim() ?? '';
    if (!text) return;
    history.push({ role: 'user', content: text });
    if (input) input.value = '';
    busy = true;
    renderChat(true);
    const r = await invoke<AiChatResult>('ai_chat', { messages: history });
    busy = false;
    if (r?.ok && r.text) {
      history.push({ role: 'assistant', content: r.text });
    } else {
      history.push({ role: 'assistant', content: `⚠ ${r?.error ?? 'Request failed'}` });
      if (r?.status === 'no_key' || r?.status === 'bad_key') {
        void invoke<VaultStatus>('vault_key_status').then((s) => paintVault(s));
      }
    }
    renderChat();
  }

  return {
    async init(vp: HTMLElement) {
      vp.innerHTML = TEMPLATE;
      el('ai-key-save')?.addEventListener('click', () => void saveKey());
      el('ai-key-del')?.addEventListener('click', () => void deleteKey());
      el('ai-send')?.addEventListener('click', () => void send());
      el('ai-input')?.addEventListener('keydown', (e) => {
        const ke = e as KeyboardEvent;
        if (ke.key === 'Enter' && !ke.shiftKey) {
          ke.preventDefault();
          void send();
        }
      });
      const s = await invoke<VaultStatus>('vault_key_status');
      paintVault(s);
      renderChat();
    },
    dispose() {},
  };
}
