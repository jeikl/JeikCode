import { Component, type ComponentChildren } from 'preact';
import { reportPerfCrash } from '../lib/perfMonitor';

interface ErrorBoundaryState {
  hasError: boolean;
  message: string;
}

interface ErrorBoundaryProps {
  children: ComponentChildren;
  scope?: string;
}

/**
 * Top-level / panel-level crash boundary so a single render exception never
 * blank-screens the entire WebUI. Reports sanitized details to the opt-in
 * `/debug/perf/crash` sink only when `JEIKCODE_PERF_TRACE=1`.
 */
export class ErrorBoundary extends Component<ErrorBoundaryProps, ErrorBoundaryState> {
  state: ErrorBoundaryState = { hasError: false, message: '' };

  static getDerivedStateFromError(err: unknown): ErrorBoundaryState {
    const message = err instanceof Error ? err.message : String(err ?? 'Unknown render error');
    return { hasError: true, message: message.slice(0, 240) };
  }

  componentDidCatch(err: unknown, info: { componentStack?: string }): void {
    const message = err instanceof Error ? err.message : String(err ?? 'Unknown render error');
    const stack = [
      err instanceof Error ? err.stack : '',
      info?.componentStack ? `\nComponentStack:${info.componentStack}` : '',
    ]
      .filter(Boolean)
      .join('\n');
    reportPerfCrash(`render_error:${this.props.scope || 'root'}`, message, stack);
  }

  private handleReload = () => {
    try {
      window.location.reload();
    } catch {
      this.setState({ hasError: false, message: '' });
    }
  };

  render() {
    if (!this.state.hasError) {
      return this.props.children;
    }
    return (
      <div
        role="alert"
        style={{
          padding: '24px',
          maxWidth: '520px',
          margin: '12vh auto',
          border: '1px solid var(--border-color, #444)',
          borderRadius: '10px',
          background: 'var(--bg-elevated, #1e1e22)',
          color: 'var(--text-primary, #f0f0f0)',
          fontFamily: 'var(--app-sans-font-family, system-ui, sans-serif)',
        }}
      >
        <h2 style={{ margin: '0 0 8px', fontSize: '16px', fontWeight: 600 }}>
          界面渲染遇到异常
        </h2>
        <p style={{ margin: '0 0 16px', fontSize: '13px', opacity: 0.85, wordBreak: 'break-word' }}>
          {this.state.message || 'Unknown error'}
        </p>
        <button
          type="button"
          onClick={this.handleReload}
          style={{
            padding: '6px 14px',
            borderRadius: '6px',
            border: '1px solid var(--border-color, #666)',
            background: 'var(--accent-color, #6366f1)',
            color: '#fff',
            cursor: 'pointer',
            fontSize: '13px',
          }}
        >
          重新加载界面
        </button>
      </div>
    );
  }
}
