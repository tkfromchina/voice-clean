import React from "react";

interface ErrorBoundaryState {
  hasError: boolean;
  message: string;
}

export class ErrorBoundary extends React.Component<
  { children: React.ReactNode },
  ErrorBoundaryState
> {
  constructor(props: { children: React.ReactNode }) {
    super(props);
    this.state = { hasError: false, message: "" };
  }

  static getDerivedStateFromError(error: Error): ErrorBoundaryState {
    return {
      hasError: true,
      message: error?.message || "界面渲染出现未知异常",
    };
  }

  render() {
    if (this.state.hasError) {
      return (
        <div className="vc-shell" style={{ padding: 20, justifyContent: "center" }}>
          <section className="vc-card" role="alert">
            <div className="vc-vp-body">
              <span className="vc-row-title">VoiceClean 界面需要重新加载</span>
              <span className="vc-inline-error">{this.state.message}</span>
              <div className="vc-vp-actions">
                <button
                  type="button"
                  className="vc-btn vc-btn--prominent"
                  onClick={() => window.location.reload()}
                >
                  重新加载界面
                </button>
              </div>
            </div>
          </section>
        </div>
      );
    }
    return this.props.children;
  }
}
