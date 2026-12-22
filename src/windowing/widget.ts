export type HostMode = "window" | "modal" | "docked";

export interface WidgetAction {
  readonly id: string;
  readonly label: string;
  readonly title: string;
  readonly onInvoke: () => void;
}

export interface WindowHostContext {
  readonly mode: HostMode;
  close(): Promise<void>;
  setTitle(title: string): Promise<void>;
  setBusy(busy: boolean): void;
}

export interface PanelWidget {
  readonly id: string;
  readonly defaultTitle: string;
  readonly headerActions?: readonly WidgetAction[];
  mount(container: HTMLElement, ctx: WindowHostContext): void | Promise<void>;
  dispose(): void | Promise<void>;
}

export type WidgetFactory = () => PanelWidget | Promise<PanelWidget>;

export const WIDGET_REGISTRY: Readonly<Record<string, WidgetFactory>> = {
  benchmark: async () => {
    const { BenchWidget } = await import("../settings/bench_widget");
    return new BenchWidget();
  },
};
