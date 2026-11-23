// 把后端（Rust / Tauri / SQLite / 系统）返回的技术错误，翻成「一句人话 + 下一步怎么做」。
//
// 原则：
// 1. 先告诉用户「发生了什么」，再告诉用户「现在该做什么」；
// 2. 原始信息不丢弃 —— 附在括号里，便于反馈与排查，但不让它当主文案；
// 3. 认不出来的错误也要说人话，不许把 `os error 2` 直接怼到脸上。

export interface FriendlyError {
  /** 给用户看的一句话（含下一步） */
  text: string;
  /** 原始技术信息（可能为空） */
  raw: string;
}

function rawOf(e: unknown): string {
  if (e == null) return "";
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message || e.name;
  if (typeof e === "object") {
    const anyE = e as Record<string, unknown>;
    // Tauri invoke 的失败有时是 { message } / { error }
    for (const key of ["message", "error", "detail"]) {
      const v = anyE[key];
      if (typeof v === "string" && v) return v;
    }
    try {
      return JSON.stringify(e);
    } catch {
      return String(e);
    }
  }
  return String(e);
}

/** 去掉 "Error: "、多行堆栈、过长尾巴，得到适合塞进括号的一行原文 */
function tidy(raw: string): string {
  let s = raw.replace(/^\s*(Error|TypeError|Exception):\s*/i, "");
  s = s.split("\n")[0].trim();
  if (s.length > 160) s = s.slice(0, 157) + "…";
  return s;
}

type Rule = { test: RegExp; say: string };

// 顺序有意义：越具体的规则越靠前。
const RULES: Rule[] = [
  {
    test: /No space left on device|os error 28|ENOSPC/i,
    say: "磁盘空间不够了。先清理一些空间再试（建议至少留出照片总体积的 2 倍）。",
  },
  {
    test: /Permission denied|Operation not permitted|os error 13|os error 1\b|EACCES/i,
    say: "没有访问权限。到「系统设置 → 隐私与安全性 → 文件与文件夹」里允许 WanFlow 访问，或换一个你有权限的文件夹。",
  },
  {
    test: /Read-only file system|os error 30/i,
    say: "目标位置是只读的（比如插入的光盘或受保护的磁盘）。换一个可写入的位置再试。",
  },
  {
    test: /No such file or directory|os error 2\b|ENOENT|文件夹不存在|文件不存在/i,
    say: "找不到这个文件或文件夹，它可能被移动或删除了。重新选一次目录再试。",
  },
  {
    test: /database is locked|database table is locked|SQLITE_BUSY/i,
    say: "数据库正被另一个操作占用（通常是导入或分析还在跑）。等当前任务结束后再试。",
  },
  {
    test: /unable to open database file|SQLITE_CANTOPEN/i,
    say: "打不开本地数据库。检查磁盘是否可写，或退出 App 重新打开；仍然失败请用整库包（.wanpack）恢复备份。",
  },
  {
    test: /no such column|no such table|SQLITE_ERROR/i,
    say: "本地数据库版本对不上。退出 App 重新打开会自动升级表结构；仍然失败请用整库包恢复备份。",
  },
  {
    test: /integrity_check|不是合法的 WanFlow 库|not a database|file is not a database/i,
    say: "这个库文件不完整或不是 WanFlow 的库。换一个 .wanpack 包再试；原来的库没有被动过。",
  },
  {
    test: /模型还没下载|模型未下载|model.*not.*(found|downloaded)/i,
    say: "分析模型还没下载。打开「智能精选」面板，点一下下载模型，完成后重试。",
  },
  {
    test: /已有.*(任务|导入|分析)|正在进行中/i,
    say: "已经有一个任务在跑了。等它结束再操作，避免两个任务抢同一个数据库。",
  },
  {
    test: /error sending request|dns error|timed out|timeout|connection refused|network|ECONN|ETIMEDOUT/i,
    say: "网络连接不上。检查网盘地址、网络或梯子后重试；本地文件夹导入不受影响。",
  },
  {
    test: /\b401\b|\b403\b|Unauthorized|Forbidden/i,
    say: "服务器拒绝了这个账号。检查用户名/密码或网盘授权后再试。",
  },
  {
    test: /Unexpected end of|JSON|serde|zip|deflate/i,
    say: "这个文件不完整或已损坏（读不完整）。换一个文件再试。",
  },
  {
    test: /Command .* not found|not found: command/i,
    say: "界面和后台版本对不上。退出 App 重新打开即可；仍然不行就重新安装一次。",
  },
  {
    test: /找不到照片图库|photoslibrary/i,
    say: "这台机器上找不到系统「照片」图库。改用「本地文件夹」导入，或在照片 App 里先建一个图库。",
  },
];

export function humanizeError(e: unknown): FriendlyError {
  const raw = rawOf(e);
  const t = tidy(raw);
  if (!t) return { text: "操作没有完成，但没有拿到原因。再试一次；如果反复出现，请反馈这个问题。", raw: "" };
  for (const rule of RULES) {
    if (rule.test.test(t)) return { text: rule.say, raw: t };
  }
  // 认不出来：仍然是「发生了什么 + 下一步」，原文放括号里。
  return {
    text: `操作没有完成：${t}。再试一次；如果反复出现，把括号里的信息发给开发者。`,
    raw: t,
  };
}

/** 只要一句人话（大多数场景用这个） */
export function errText(e: unknown): string {
  return humanizeError(e).text;
}

/** 要不要把原始信息折叠展示（技术细节） */
export function errRaw(e: unknown): string {
  return humanizeError(e).raw;
}
