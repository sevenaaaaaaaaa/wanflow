import { reactive } from "vue";

// 全局二次确认。用法：
//   if (!(await askConfirm({ title: "移除这个来源？", body: "…", danger: true }))) return;
// 只为「点了就回不去」的动作准备：移除来源、删除精选集、移出精选集、删除家人。
// 普通操作不要弹 —— 弹多了用户会闭眼点「确定」。

export interface ConfirmOptions {
  title: string;
  body?: string;
  /** 说明「不会发生什么」，用来消除用户对原图的恐惧，例如「照片本体不会被删除」 */
  reassure?: string;
  confirmText?: string;
  cancelText?: string;
  danger?: boolean;
}

interface ConfirmState {
  open: boolean;
  opts: Required<Omit<ConfirmOptions, "body" | "reassure">> & Pick<ConfirmOptions, "body" | "reassure">;
  resolve: ((v: boolean) => void) | null;
}

export const confirmState = reactive<ConfirmState>({
  open: false,
  opts: {
    title: "",
    body: undefined,
    reassure: undefined,
    confirmText: "确认",
    cancelText: "取消",
    danger: false,
  },
  resolve: null,
});

export function askConfirm(options: ConfirmOptions | string): Promise<boolean> {
  const opts: ConfirmOptions = typeof options === "string" ? { title: options } : options;
  // 上一个还没答完就被新请求覆盖：按「取消」结算，避免 Promise 悬挂。
  if (confirmState.resolve) confirmState.resolve(false);
  confirmState.opts = {
    title: opts.title,
    body: opts.body,
    reassure: opts.reassure,
    confirmText: opts.confirmText ?? (opts.danger ? "确认删除" : "确认"),
    cancelText: opts.cancelText ?? "取消",
    danger: opts.danger ?? false,
  };
  confirmState.open = true;
  return new Promise<boolean>((resolve) => {
    confirmState.resolve = resolve;
  });
}

export function settleConfirm(value: boolean) {
  const r = confirmState.resolve;
  confirmState.resolve = null;
  confirmState.open = false;
  r?.(value);
}
