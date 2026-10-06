// Crash isolation for the active panel. Without this, a render error in any one
// panel (or a lazy chunk that fails to load) unmounts the whole React tree and
// leaves a blank window — titlebar and sidebar included. With it, only the panel
// viewport shows the error; navigation keeps working and the user can retry.
// App keys this by panel id, so switching panels always starts with a clean slate.
import { Component, type ErrorInfo, type ReactNode } from 'react';

// Chromium/WebView2: "Failed to fetch dynamically imported module"; WebKit:
// "Importing a module script failed".
const isChunkLoadError = (e: Error | null) =>
  !!e && /dynamically imported module|Importing a module script failed/i.test(e.message);

type Props ={ title: string; onRetry?: () => void; children: ReactNode };
type State = { error: Error | null };

export class PanelBoundary extends Component<Props, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error(`[panel] "${this.props.title}" crashed:`, error, info.componentStack);
  }

  // A render error recovers by remounting (onRetry lets App drop its cached lazy
  // component). A failed chunk load can't: the browser's module map caches the
  // failed import for that URL, so only a full reload fetches it again.
  private retry = () => {
    if (isChunkLoadError(this.state.error)) {
      window.location.reload();
      return;
    }
    this.props.onRetry?.();
    this.setState({ error: null });
  };

  render() {
    const { error } = this.state;
    if (!error) return this.props.children;
    return (
      <>
        <div className="page-header">
          <div className="page-title">{this.props.title}</div>
          <div className="page-sub">This panel hit an error and was stopped. The rest of GridLock is unaffected.</div>
        </div>
        <div className="card" role="alert">
          <div className="card-title">Something went wrong</div>
          <pre style={{ whiteSpace: 'pre-wrap', wordBreak: 'break-word', opacity: 0.8, margin: '8px 0 12px' }}>
            {error.message || String(error)}
          </pre>
          <div className="btn-row">
            <button type="button" className="btn btn-primary" onClick={this.retry}>Try again</button>
          </div>
        </div>
      </>
    );
  }
}
