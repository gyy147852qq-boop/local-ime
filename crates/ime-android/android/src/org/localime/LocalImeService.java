package org.localime;

import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.res.ColorStateList;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.inputmethodservice.InputMethodService;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.InputType;
import android.text.SpannableString;
import android.text.Spanned;
import android.text.style.ForegroundColorSpan;
import android.text.style.RelativeSizeSpan;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.List;

/**
 * Android 输入法薄壳（M2.3）。
 *
 * UI 参考 Gboard（Material You 浅色：白色圆角键、顶部候选/工具栏条、回车键随场景变色）
 * 与微信输入法/搜狗（候选条 + 表情/剪贴板/符号入口、中英一键切换、空格上屏）。
 * 交互补齐：候选翻页/展开面板、长按候选固定或删除、退格上滑删整段、双击空格句号、
 * Shift 大写/双击锁大写、按键震动。
 * 拼音解码、整句与 4M 重排全部在 Rust 的 ime-core（libime_android.so）里；数据只在应用私有目录，不联网。
 */
public class LocalImeService extends InputMethodService {
    private static final String DATA_VERSION = "1";

    // 配色（浅色为 Gboard 默认，暗色由 applyTheme 跟随系统切换）
    private int C_BG = 0xFFF2F3F5;          // 键盘底色
    private int C_KEY = 0xFFFFFFFF;         // 普通键
    private int C_KEY_SPECIAL = 0xFFDCE0E6; // 功能键
    private int C_KEY_ACCENT = 0xFFE65014;  // 强调键（回车）
    private int C_TEXT = 0xFF1F1F1F;
    private int C_TEXT_MUTED = 0xFF6B7280;
    private int C_CAND_FIRST = 0xFFE65014;
    private boolean isNightMode() {
        int uiMode = getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK;
        return uiMode == Configuration.UI_MODE_NIGHT_YES;
    }
    private void applyTheme() {
        if (isNightMode()) {
            C_BG = 0xFF111214;
            C_KEY = 0xFF2B2D32;
            C_KEY_SPECIAL = 0xFF1C1E22;
            C_KEY_ACCENT = 0xFFE65014;
            C_TEXT = 0xFFECEDEF;
            C_TEXT_MUTED = 0xFF9AA0A6;
            C_CAND_FIRST = 0xFFFF8A50;
        } else {
            C_BG = 0xFFF2F3F5;
            C_KEY = 0xFFFFFFFF;
            C_KEY_SPECIAL = 0xFFDCE0E6;
            C_KEY_ACCENT = 0xFFE65014;
            C_TEXT = 0xFF1F1F1F;
            C_TEXT_MUTED = 0xFF6B7280;
            C_CAND_FIRST = 0xFFE65014;
        }
    }

    // 页面
    private static final int PAGE_ALPHA = 0;
    private static final int PAGE_SYMBOL = 1;
    private static final int PAGE_EMOJI = 2;

    /** 候选条一页显示几个（超出用 ‹ › 翻页，▾ 展开全部）。 */
    private static final int PAGE_SIZE = 5;
    /** 退格上滑删整段的滑动阈值（dp）。 */
    private static final int SLIDE_UP_DELETE_DP = 28;
    /** 双击空格的判定间隔（ms）。 */
    private static final long DOUBLE_SPACE_MS = 360;

    private static final String[] ROW1 = {"q", "w", "e", "r", "t", "y", "u", "i", "o", "p"};
    private static final String[] ROW2 = {"a", "s", "d", "f", "g", "h", "j", "k", "l"};
    private static final String[] ROW3 = {"z", "x", "c", "v", "b", "n", "m"};

    private static final String[] SYM_ROW1 = {"1", "2", "3", "4", "5", "6", "7", "8", "9", "0"};
    private static final String[] SYM_ROW2 = {"-", "/", ":", ";", "(", ")", "¥", "&", "@", "\""};
    private static final String[] SYM_ROW3 = {"#", "%", "'", "、", "？", "！", "：", "；", "“", "”"};

    private static final String[] EMOJI_ALL = {
        "😀", "😄", "😁", "😂", "🤣", "😊", "😍", "🥰", "😘", "😎",
        "🤔", "🤗", "😏", "😢", "😭", "😤", "😡", "😱", "😴", "🤤",
        "👍", "👎", "👌", "🙏", "👏", "💪", "👊", "❤️", "💔", "🎉",
        "🌹", "🔥", "✨", "🌈", "⭐", "🍺", "☕", "🍜", "🚀", "✅"
    };

    private LinearLayout candidateBar;
    private TextView preeditView;
    private LinearLayout keyboardHost;
    private TextView spaceKey;

    private boolean ready = false;
    private String initMsg = "";
    private String preedit = "";
    private final List<String> candidates = new ArrayList<String>();

    private int page = PAGE_ALPHA;
    private boolean english = false;
    private boolean shift = false;      // 单次大写（英文模式或中文模式下敲一个大写英文）
    private boolean capsLock = false;   // 英文模式下双击 ⇧ 锁定大写
    private boolean autoCap = false;    // 英文模式句首自动大写（普通文本框启用，密码/邮箱/网址不启用）
    private long lastShiftTap = 0;
    private boolean clipPending = false;
    private String clipText = "";

    // 候选翻页 / 展开 / 长按操作
    private int candPage = 0;
    private boolean candExpanded = false;
    private int actionIdx = -1;
    private String actionText = "";

    // 双击空格句号
    private long lastSpaceUp = 0;
    private boolean lastCommitWasSpace = false;

    private final Handler repeatHandler = new Handler(Looper.getMainLooper());
    private Runnable repeatAction;

    @Override
    public void onCreate() {
        super.onCreate();
        ensureEngine();
    }

    @Override
    public boolean onEvaluateFullscreenMode() {
        return false;
    }

    private int dp(int v) {
        return (int) TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }

    // ---------- 引擎初始化与资源解压 ----------

    private void ensureEngine() {
        try {
            File dataDir = new File(getFilesDir(), "data");
            if (!dataDir.exists()) {
                dataDir.mkdirs();
            }
            File marker = new File(dataDir, ".asset_version");
            String ver = readSmall(marker);
            if (!DATA_VERSION.equals(ver)) {
                copyAsset("lexicon.bin", new File(dataDir, "lexicon.bin"));
                copyAsset("sentence-model-4m.safetensors", new File(dataDir, "sentence-model-4m.safetensors"));
                writeSmall(marker, DATA_VERSION);
            }
            File userFile = new File(getFilesDir(), "user_model.json");
            ready = LocalIme.nativeInit(dataDir.getAbsolutePath(), userFile.getAbsolutePath());
            if (ready) {
                initMsg = LocalIme.nativeRerankerEnabled()
                        ? "本地拼音 · 离线词典 + 4M 重排"
                        : "本地拼音 · 离线词典";
            } else {
                initMsg = "引擎初始化失败：" + LocalIme.nativeLastError();
            }
        } catch (Throwable t) {
            ready = false;
            initMsg = "引擎初始化异常：" + t;
        }
    }

    private static String readSmall(File f) {
        if (!f.exists()) {
            return null;
        }
        FileInputStream in = null;
        try {
            in = new FileInputStream(f);
            byte[] buf = new byte[64];
            int n = in.read(buf);
            return n <= 0 ? null : new String(buf, 0, n, "UTF-8").trim();
        } catch (IOException e) {
            return null;
        } finally {
            closeQuietly(in);
        }
    }

    private static void writeSmall(File f, String text) {
        FileOutputStream out = null;
        try {
            out = new FileOutputStream(f);
            out.write(text.getBytes("UTF-8"));
        } catch (IOException e) {
            // 忽略：下次启动会重新解压
        } finally {
            closeQuietly(out);
        }
    }

    private void copyAsset(String name, File dest) throws IOException {
        InputStream in = getAssets().open(name);
        OutputStream out = new FileOutputStream(dest);
        try {
            byte[] buf = new byte[64 * 1024];
            int n;
            while ((n = in.read(buf)) > 0) {
                out.write(buf, 0, n);
            }
        } finally {
            closeQuietly(in);
            closeQuietly(out);
        }
    }

    private static void closeQuietly(java.io.Closeable c) {
        if (c != null) {
            try {
                c.close();
            } catch (IOException ignored) {
            }
        }
    }

    // ---------- 界面搭建 ----------

    private boolean viewNight;
    @Override
    public void onConfigurationChanged(Configuration newConfig) {
        super.onConfigurationChanged(newConfig);
        // 系统切换深浅色时，若键盘正在显示就按新配色重建
        boolean night = (newConfig.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
        if (night != viewNight && isInputViewShown()) {
            viewNight = night;
            setInputView(onCreateInputView());
        }
    }

    @Override
    public View onCreateInputView() {
        applyTheme();
        viewNight = isNightMode();
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(C_BG);

        // 候选 / 工具条（Gboard suggestion strip 位置）
        HorizontalScrollView scroll = new HorizontalScrollView(this);
        scroll.setHorizontalScrollBarEnabled(false);
        scroll.setFillViewport(true);
        scroll.setBackgroundColor(C_BG);
        candidateBar = new LinearLayout(this);
        candidateBar.setOrientation(LinearLayout.HORIZONTAL);
        candidateBar.setGravity(Gravity.CENTER_VERTICAL);
        scroll.addView(candidateBar, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.MATCH_PARENT));
        root.addView(scroll, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(46)));

        // 组字拼音行（靠左显示）
        preeditView = new TextView(this);
        preeditView.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        preeditView.setPadding(dp(14), 0, dp(14), 0);
        preeditView.setTextSize(TypedValue.COMPLEX_UNIT_SP, 17);
        preeditView.setTextColor(C_TEXT_MUTED);
        preeditView.setSingleLine(true);
        root.addView(preeditView, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(26)));

        // 键盘区（随模式/页面重建）
        keyboardHost = new LinearLayout(this);
        keyboardHost.setOrientation(LinearLayout.VERTICAL);
        keyboardHost.setPadding(dp(3), 0, dp(3), dp(4));
        root.addView(keyboardHost, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        rebuildKeyboard();
        refreshUi();
        return root;
    }

    private GradientDrawable roundRect(int color, int radiusDp) {
        GradientDrawable d = new GradientDrawable();
        d.setColor(color);
        d.setCornerRadius(dp(radiusDp));
        return d;
    }

    private View makeKey(String label, float weight, int bgColor, int textColor, float textSizeSp) {
        TextView tv = new TextView(this);
        tv.setText(label);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, textSizeSp);
        tv.setTextColor(textColor);
        tv.setGravity(Gravity.CENTER);
        tv.setSingleLine(true);
        tv.setIncludeFontPadding(false);
        tv.setClickable(true);
        tv.setFocusable(false);
        GradientDrawable shape = roundRect(bgColor, 9);
        tv.setBackground(new RippleDrawable(ColorStateList.valueOf(0x33000000), shape, null));
        LinearLayout.LayoutParams lp = new LinearLayout.LayoutParams(
                0, ViewGroup.LayoutParams.MATCH_PARENT, weight);
        lp.setMargins(dp(3), dp(3), dp(3), dp(3));
        tv.setLayoutParams(lp);
        // 普通点击型按键的震动反馈（返回 false 让后续 click 正常触发）
        tv.setOnTouchListener(new View.OnTouchListener() {
            @Override
            public boolean onTouch(View v, MotionEvent event) {
                if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
                    v.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
                }
                return false;
            }
        });
        return tv;
    }

    private LinearLayout makeRow(int heightDp) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setLayoutParams(new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, dp(heightDp)));
        return row;
    }

    /** 26 键字母键：只有字母本身（不显示、不输出 @# 等符号），带按键震动。 */
    private TextView makeLetterKey(final char lower, float weight, boolean upper) {
        final String main = upper ? String.valueOf(Character.toUpperCase(lower)) : String.valueOf(lower);
        final TextView key = (TextView) makeKey(main, weight, C_KEY, C_TEXT, 22);
        key.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                onLetter(lower);
            }
        });
        return key;
    }

    /** 键盘是否处于字母页（用于决定 26 键/符号页/表情页）。 */
    private void rebuildKeyboard() {
        if (keyboardHost == null) {
            return;
        }
        keyboardHost.removeAllViews();
        spaceKey = null;
        if (candExpanded) {
            buildCandidatePanel();
        } else if (page == PAGE_SYMBOL) {
            buildSymbolPage();
        } else if (page == PAGE_EMOJI) {
            buildEmojiPage();
        } else {
            buildAlphaPage();
        }
    }

    private void buildAlphaPage() {
        boolean upper = english && (shift || capsLock);
        // 第一行 q-p
        LinearLayout r1 = makeRow(53);
        for (final String k : ROW1) {
            r1.addView(makeLetterKey(k.charAt(0), 1f, upper));
        }
        keyboardHost.addView(r1);

        // 第二行 a-l（左右各留 0.35 权重，模仿 Gboard 缩进）
        LinearLayout r2 = makeRow(53);
        View padL = new View(this);
        padL.setLayoutParams(new LinearLayout.LayoutParams(0, 1, 0.35f));
        r2.addView(padL);
        for (final String k : ROW2) {
            r2.addView(makeLetterKey(k.charAt(0), 1f, upper));
        }
        View padR = new View(this);
        padR.setLayoutParams(new LinearLayout.LayoutParams(0, 1, 0.35f));
        r2.addView(padR);
        keyboardHost.addView(r2);

        // 第三行 ⇧ z-m ⌫
        LinearLayout r3 = makeRow(53);
        boolean shiftActive = shift || capsLock;
        TextView shiftKey = (TextView) makeKey(capsLock ? "⇪" : "⇧", 1.35f,
                shiftActive ? 0xFFB7C4D6 : C_KEY_SPECIAL, shiftActive ? 0xFF17324D : C_TEXT, 20);
        shiftKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                long now = SystemClock.uptimeMillis();
                if (english && now - lastShiftTap < 350) {
                    // 英文模式双击 ⇧ → 锁大写；再双击解除
                    capsLock = !capsLock;
                    shift = false;
                } else {
                    shift = !shift;
                }
                lastShiftTap = now;
                rebuildKeyboard();
                refreshUi();
            }
        });
        r3.addView(shiftKey);
        for (final String k : ROW3) {
            r3.addView(makeLetterKey(k.charAt(0), 1f, upper));
        }
        TextView delKey = (TextView) makeKey("⌫", 1.35f, C_KEY_SPECIAL, C_TEXT, 20);
        bindBackspaceRepeat(delKey);
        r3.addView(delKey);
        keyboardHost.addView(r3);

        // 第四行 123 ， 中/英 空格 。 回车
        LinearLayout r4 = makeRow(53);
        TextView symKey = (TextView) makeKey("123", 1.05f, C_KEY_SPECIAL, C_TEXT, 17);
        symKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                page = PAGE_SYMBOL;
                rebuildKeyboard();
            }
        });
        r4.addView(symKey);

        TextView commaKey = (TextView) makeKey(english ? "," : "，", 0.85f, C_KEY_SPECIAL, C_TEXT, 19);
        commaKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                onPunct(english ? "," : "，");
            }
        });
        r4.addView(commaKey);

        TextView langKey = (TextView) makeKey(english ? "中" : "英", 0.95f, C_KEY_SPECIAL, C_TEXT, 17);
        langKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                toggleLanguage();
            }
        });
        r4.addView(langKey);

        spaceKey = (TextView) makeKey(spaceLabel(), 2.9f, C_KEY_SPECIAL, C_TEXT, 15);
        bindSpace(spaceKey);
        r4.addView(spaceKey);

        TextView dotKey = (TextView) makeKey(english ? "." : "。", 0.85f, C_KEY_SPECIAL, C_TEXT, 19);
        dotKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                onPunct(english ? "." : "。");
            }
        });
        r4.addView(dotKey);

        TextView enterKey = (TextView) makeKey(enterLabel(), 1.45f, C_KEY_ACCENT, 0xFFFFFFFF, 15);
        enterKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                doEnter();
            }
        });
        r4.addView(enterKey);
        keyboardHost.addView(r4);
    }

    private void buildSymbolPage() {
        addSymbolRow(SYM_ROW1);
        addSymbolRow(SYM_ROW2);
        addSymbolRow(SYM_ROW3);
        LinearLayout r4 = makeRow(53);
        TextView abcKey = (TextView) makeKey("ABC", 1.4f, C_KEY_SPECIAL, C_TEXT, 16);
        abcKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                page = PAGE_ALPHA;
                rebuildKeyboard();
            }
        });
        r4.addView(abcKey);
        TextView commaKey = (TextView) makeKey("，", 0.8f, C_KEY, C_TEXT, 20);
        commaKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                commitDirect("，");
            }
        });
        r4.addView(commaKey);
        TextView space = (TextView) makeKey("空格", 2.2f, C_KEY_SPECIAL, C_TEXT, 15);
        space.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                commitDirect(" ");
            }
        });
        r4.addView(space);
        TextView dotKey = (TextView) makeKey("。", 0.8f, C_KEY, C_TEXT, 20);
        dotKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                commitDirect("。");
            }
        });
        r4.addView(dotKey);
        TextView delKey = (TextView) makeKey("⌫", 1.3f, C_KEY_SPECIAL, C_TEXT, 20);
        bindBackspaceRepeat(delKey);
        r4.addView(delKey);
        keyboardHost.addView(r4);
    }

    private void addSymbolRow(String[] labels) {
        LinearLayout row = makeRow(53);
        for (final String s : labels) {
            TextView key = (TextView) makeKey(s, 1f, C_KEY, C_TEXT, s.length() > 1 ? 16 : 21);
            key.setOnClickListener(new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    commitDirect(s);
                }
            });
            row.addView(key);
        }
        keyboardHost.addView(row);
    }

    private void buildEmojiPage() {
        for (int r = 0; r < EMOJI_ALL.length / 10; r++) {
            LinearLayout row = makeRow(53);
            for (int c = 0; c < 10; c++) {
                final String e = EMOJI_ALL[r * 10 + c];
                TextView key = (TextView) makeKey(e, 1f, C_KEY, C_TEXT, 22);
                key.setOnClickListener(new View.OnClickListener() {
                    @Override
                    public void onClick(View v) {
                        commitDirect(e);
                    }
                });
                row.addView(key);
            }
            keyboardHost.addView(row);
        }
        LinearLayout r4 = makeRow(53);
        TextView abcKey = (TextView) makeKey("ABC", 1.4f, C_KEY_SPECIAL, C_TEXT, 16);
        abcKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                page = PAGE_ALPHA;
                rebuildKeyboard();
            }
        });
        r4.addView(abcKey);
        TextView space = (TextView) makeKey("空格", 2.6f, C_KEY_SPECIAL, C_TEXT, 15);
        space.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                commitDirect(" ");
            }
        });
        r4.addView(space);
        TextView delKey = (TextView) makeKey("⌫", 1.3f, C_KEY_SPECIAL, C_TEXT, 20);
        bindBackspaceRepeat(delKey);
        r4.addView(delKey);
        TextView enterKey = (TextView) makeKey(enterLabel(), 1.45f, C_KEY_ACCENT, 0xFFFFFFFF, 15);
        enterKey.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                doEnter();
            }
        });
        r4.addView(enterKey);
        keyboardHost.addView(r4);
    }

    /** ▾ 展开后的「全部候选」面板：替代键盘区，可滚动，点选上屏、长按固定/删除。 */
    private void buildCandidatePanel() {
        LinearLayout header = makeRow(40);
        TextView hint = new TextView(this);
        hint.setText("全部候选 " + candidates.size() + " 个 · 点选上屏，长按可固定/删除");
        hint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        hint.setTextColor(C_TEXT_MUTED);
        hint.setGravity(Gravity.CENTER_VERTICAL);
        hint.setPadding(dp(10), 0, dp(6), 0);
        header.addView(hint, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1f));
        TextView collapse = (TextView) makeKey("收起 ▴", 0.9f, C_KEY_SPECIAL, C_TEXT, 15);
        collapse.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                candExpanded = false;
                rebuildKeyboard();
                refreshUi();
            }
        });
        header.addView(collapse);
        keyboardHost.addView(header);

        ScrollView sv = new ScrollView(this);
        sv.setFillViewport(true);
        LinearLayout grid = new LinearLayout(this);
        grid.setOrientation(LinearLayout.VERTICAL);
        final int cols = 4;
        for (int start = 0; start < candidates.size(); start += cols) {
            LinearLayout row = makeRow(49);
            for (int c = 0; c < cols; c++) {
                int idx = start + c;
                if (idx < candidates.size()) {
                    row.addView(makeGridCell(idx, candidates.get(idx)));
                } else {
                    View pad = new View(this);
                    pad.setLayoutParams(new LinearLayout.LayoutParams(0, 1, 1f));
                    row.addView(pad);
                }
            }
            grid.addView(row);
        }
        sv.addView(grid, new ViewGroup.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        keyboardHost.addView(sv, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(248)));
    }

    private TextView makeGridCell(final int idx, String label) {
        TextView cell = (TextView) makeKey(label, 1f, C_KEY, idx == 0 ? C_CAND_FIRST : C_TEXT, 17);
        cell.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                pick(idx);
            }
        });
        cell.setOnLongClickListener(new View.OnLongClickListener() {
            @Override
            public boolean onLongClick(View v) {
                v.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
                if (idx < candidates.size()) {
                    actionIdx = idx;
                    actionText = candidates.get(idx);
                    refreshUi();
                }
                return true;
            }
        });
        return cell;
    }

    private String enterLabel() {
        EditorInfo ei = getCurrentInputEditorInfo();
        int action = ei == null ? EditorInfo.IME_ACTION_UNSPECIFIED : (ei.imeOptions & EditorInfo.IME_MASK_ACTION);
        switch (action) {
            case EditorInfo.IME_ACTION_SEND:
                return "发送";
            case EditorInfo.IME_ACTION_SEARCH:
                return "搜索";
            case EditorInfo.IME_ACTION_GO:
                return "前往";
            case EditorInfo.IME_ACTION_NEXT:
                return "下一步";
            case EditorInfo.IME_ACTION_DONE:
                return "完成";
            default:
                return "回车";
        }
    }

    private String spaceLabel() {
        if (preedit != null && !preedit.isEmpty()) {
            return "选定";
        }
        return "空格";
    }

    // ---------- 按键行为 ----------

    private void onLetter(char lower) {
        // 英文模式，或中文模式下按了 ⇧ / 锁了大写 → 直接上屏英文字母
        if (english || shift || capsLock) {
            boolean upper = shift || capsLock;
            String out = upper ? String.valueOf(Character.toUpperCase(lower)) : String.valueOf(lower);
            commitDirect(out);
            if (shift) {
                shift = false;
                rebuildKeyboard();
                refreshUi();
            }
            return;
        }
        if (!ready) {
            refreshUi();
            return;
        }
        if (page != PAGE_ALPHA) {
            page = PAGE_ALPHA;
            rebuildKeyboard();
        }
        clipPending = false;
        lastCommitWasSpace = false;
        applyState(LocalIme.nativeKey((int) lower));
        updateComposing();
    }

    private void toggleLanguage() {
        if (!preedit.isEmpty()) {
            // 先把未上屏的拼音处理掉，避免状态错乱
            pick(0);
        }
        english = !english;
        shift = english && autoCap;
        capsLock = false;
        if (english) {
            page = PAGE_ALPHA;
        }
        rebuildKeyboard();
        refreshUi();
        updateComposing();
    }

    private void commitDirect(String text) {
        if (!preedit.isEmpty()) {
            pick(0);
        }
        InputConnection ic = getCurrentInputConnection();
        if (ic != null && text != null && !text.isEmpty()) {
            ic.commitText(text, 1);
        }
        clipPending = false;
        lastCommitWasSpace = false;
        updateAutoCap(text);
        refreshUi();
    }

    /** 英文模式句首自动大写：上屏以 . ! ? 中文句末标点或换行结尾 → 下一字母大写；上屏字母数字 → 取消大写。 */
    private void updateAutoCap(String text) {
        if (!english || !autoCap || capsLock || text == null || text.isEmpty()) {
            return;
        }
        char last = 0;
        for (int i = text.length() - 1; i >= 0; i--) {
            char c = text.charAt(i);
            if (c != 32) {
                last = c;
                break;
            }
        }
        if (last == 0) {
            return;
        }
        boolean end = ".!?\u3002\uFF01\uFF1F\n".indexOf(last) >= 0;
        boolean letterOrDigit = Character.isLetterOrDigit(last);
        boolean want = end ? true : (letterOrDigit ? false : shift);
        if (want != shift) {
            shift = want;
            rebuildKeyboard();
        }
    }

    private void onPunct(String p) {
        if (!preedit.isEmpty() || clipPending) {
            pick(0);
        }
        commitDirect(p);
    }

    /** 退格：单击删一个；按住 420ms 后每 65ms 连删；按住时上滑 → 删掉光标前整段文字。 */
    private void bindBackspaceRepeat(TextView key) {
        key.setOnTouchListener(new View.OnTouchListener() {
            private boolean repeating = false;
            private boolean repeatFired = false;
            private boolean slidUp = false;
            private float downY = 0;

            private void cancelRepeat() {
                repeating = false;
                if (repeatAction != null) {
                    repeatHandler.removeCallbacks(repeatAction);
                    repeatAction = null;
                }
            }

            @Override
            public boolean onTouch(View v, MotionEvent event) {
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        v.setPressed(true);
                        v.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
                        downY = event.getY();
                        slidUp = false;
                        repeatFired = false;
                        repeating = true;
                        cancelRepeat();
                        repeating = true;
                        repeatAction = new Runnable() {
                            @Override
                            public void run() {
                                if (repeating) {
                                    repeatFired = true;
                                    doBackspace();
                                    repeatHandler.postDelayed(this, 65);
                                }
                            }
                        };
                        repeatHandler.postDelayed(repeatAction, 420);
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        if (!slidUp && event.getActionMasked() == MotionEvent.ACTION_MOVE
                                && downY - event.getY() > dp(SLIDE_UP_DELETE_DP)) {
                            slidUp = true;
                            cancelRepeat();
                            v.setPressed(false);
                            v.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
                            deleteSegment();
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        boolean wasSlid = slidUp;
                        boolean fired = repeatFired;
                        cancelRepeat();
                        v.setPressed(false);
                        if (event.getActionMasked() == MotionEvent.ACTION_UP && !wasSlid && !fired) {
                            doBackspace();
                        }
                        return true;
                    default:
                        return false;
                }
            }
        });
    }

    /** 空格：单击上屏/空格（中文空闲时双击出句号）；左右滑动移动光标（Gboard / 微信输入法 手势光标）。 */
    private void bindSpace(TextView key) {
        key.setOnTouchListener(new View.OnTouchListener() {
            private float downX = 0;
            private float lastStepX = 0;
            private boolean moved = false;

            @Override
            public boolean onTouch(View v, MotionEvent event) {
                switch (event.getActionMasked()) {
                    case MotionEvent.ACTION_DOWN:
                        downX = event.getX();
                        lastStepX = downX;
                        moved = false;
                        v.setPressed(true);
                        v.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
                        return true;
                    case MotionEvent.ACTION_MOVE:
                        float dx = event.getX() - lastStepX;
                        int stepPx = dp(22);
                        InputConnection ic = getCurrentInputConnection();
                        if (Math.abs(event.getX() - downX) > dp(18)) {
                            moved = true;
                        }
                        if (moved && ic != null && Math.abs(dx) >= stepPx) {
                            int code = dx > 0 ? KeyEvent.KEYCODE_DPAD_RIGHT : KeyEvent.KEYCODE_DPAD_LEFT;
                            ic.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, code));
                            ic.sendKeyEvent(new KeyEvent(KeyEvent.ACTION_UP, code));
                            lastStepX = event.getX();
                        }
                        return true;
                    case MotionEvent.ACTION_UP:
                    case MotionEvent.ACTION_CANCEL:
                        v.setPressed(false);
                        if (!moved && event.getActionMasked() == MotionEvent.ACTION_UP) {
                            doSpace();
                        }
                        return true;
                    default:
                        return false;
                }
            }
        });
    }

    private void doBackspace() {
        lastCommitWasSpace = false;
        if (english || preedit.isEmpty()) {
            InputConnection ic = getCurrentInputConnection();
            if (ic != null) {
                ic.deleteSurroundingText(1, 0);
            }
            if (!english && preedit.isEmpty()) {
                refreshUi();
            }
            return;
        }
        if (!ready) {
            return;
        }
        clipPending = false;
        applyState(LocalIme.nativeBackspace());
        updateComposing();
    }

    /** 退格上滑：组字中清空整串拼音；否则删掉光标前连续的一段文字（到标点/空白为止，最多 30 字）。 */
    private void deleteSegment() {
        lastCommitWasSpace = false;
        if (!english && !preedit.isEmpty()) {
            if (ready) {
                LocalIme.nativeClear();
            }
            applyState("");
            updateComposing();
            return;
        }
        InputConnection ic = getCurrentInputConnection();
        if (ic == null) {
            return;
        }
        CharSequence before = ic.getTextBeforeCursor(64, 0);
        if (before == null || before.length() == 0) {
            return;
        }
        String s = before.toString();
        int i = s.length();
        int min = Math.max(0, s.length() - 30);
        while (i > min && isWordChar(s.charAt(i - 1))) {
            i--;
        }
        int n;
        if (i == s.length()) {
            // 光标前就是标点/空白：只删这一个字符
            n = 1;
        } else {
            n = s.length() - i;
        }
        ic.deleteSurroundingText(n, 0);
        refreshUi();
    }

    private static boolean isWordChar(char c) {
        if (Character.isWhitespace(c)) {
            return false;
        }
        return Character.isLetterOrDigit(c);
    }

    private void doSpace() {
        if (!preedit.isEmpty() || clipPending) {
            pick(0);
            return;
        }
        InputConnection ic = getCurrentInputConnection();
        if (ic == null) {
            return;
        }
        long now = SystemClock.uptimeMillis();
        if (!english && lastCommitWasSpace && now - lastSpaceUp <= DOUBLE_SPACE_MS) {
            // 双击空格 → 句号：把刚上屏的空格换成「。」
            ic.deleteSurroundingText(1, 0);
            ic.commitText("。", 1);
            lastCommitWasSpace = false;
            lastSpaceUp = 0;
            return;
        }
        ic.commitText(" ", 1);
        lastCommitWasSpace = true;
        lastSpaceUp = now;
    }

    private void doEnter() {
        lastCommitWasSpace = false;
        if (!preedit.isEmpty() || clipPending) {
            pick(0);
            return;
        }
        EditorInfo ei = getCurrentInputEditorInfo();
        int action = ei == null ? EditorInfo.IME_ACTION_UNSPECIFIED : (ei.imeOptions & EditorInfo.IME_MASK_ACTION);
        if (action != EditorInfo.IME_ACTION_UNSPECIFIED && action != EditorInfo.IME_ACTION_NONE) {
            if (sendDefaultEditorAction(true)) {
                return;
            }
        }
        sendDownUpKeyEvents(KeyEvent.KEYCODE_ENTER);
    }

    private void openClipboard() {
        String text = "";
        try {
            ClipboardManager cm = (ClipboardManager) getSystemService(Context.CLIPBOARD_SERVICE);
            if (cm != null && cm.hasPrimaryClip()) {
                ClipData clip = cm.getPrimaryClip();
                if (clip != null && clip.getItemCount() > 0) {
                    CharSequence cs = clip.getItemAt(0).coerceToText(this);
                    if (cs != null) {
                        text = cs.toString();
                    }
                }
            }
        } catch (Throwable ignored) {
        }
        if (text != null && text.length() > 120) {
            text = text.substring(0, 120) + "…";
        }
        clipText = text == null ? "" : text;
        clipPending = !clipText.isEmpty();
        refreshUi();
    }

    // ---------- 状态与输入逻辑 ----------

    private void applyState(String state) {
        if (state == null) {
            state = "";
        }
        String[] parts = state.split("\n", -1);
        preedit = parts.length > 0 ? parts[0] : "";
        candidates.clear();
        clipPending = false;
        for (int i = 1; i < parts.length; i++) {
            if (!parts[i].isEmpty()) {
                candidates.add(parts[i]);
            }
        }
        boolean wasExpanded = candExpanded;
        candPage = 0;
        actionIdx = -1;
        actionText = "";
        candExpanded = false;
        refreshUi();
        if (wasExpanded) {
            rebuildKeyboard();
        }
        if (spaceKey != null) {
            spaceKey.setText(spaceLabel());
        }
    }

    private void updateComposing() {
        InputConnection ic = getCurrentInputConnection();
        if (ic == null) {
            return;
        }
        if (preedit.isEmpty()) {
            ic.finishComposingText();
        } else {
            ic.setComposingText(preedit, 1);
        }
    }

    private void pick(int idx) {
        lastCommitWasSpace = false;
        if (clipPending) {
            String t = clipText;
            clipPending = false;
            candidates.clear();
            preedit = "";
            InputConnection ic = getCurrentInputConnection();
            if (ic != null && t != null && !t.isEmpty()) {
                ic.commitText(t, 1);
            }
            refreshUi();
            return;
        }
        if (!ready) {
            return;
        }
        String out = LocalIme.nativePick(idx);
        InputConnection ic = getCurrentInputConnection();
        if (out != null && !out.isEmpty() && ic != null) {
            ic.commitText(out, 1);
        }
        applyState(LocalIme.nativeState());
    }

    private void clearAll() {
        if (ready) {
            LocalIme.nativeClear();
        }
        clipPending = false;
        clipText = "";
        applyState("");
        updateComposing();
    }

    @Override
    public void onStartInput(EditorInfo attribute, boolean restarting) {
        super.onStartInput(attribute, restarting);
        english = false;
        shift = false;
        capsLock = false;
        page = PAGE_ALPHA;
        candExpanded = false;
        clearAll();
        // 按输入框类型自适应：数字/电话/日期时间直接进数字符号页；密码/邮箱/网址直接用英文键盘
        autoCap = false;
        if (attribute != null) {
            int cls = attribute.inputType & InputType.TYPE_MASK_CLASS;
            int var = attribute.inputType & InputType.TYPE_MASK_VARIATION;
            if (cls == InputType.TYPE_CLASS_NUMBER || cls == InputType.TYPE_CLASS_PHONE
                    || cls == InputType.TYPE_CLASS_DATETIME) {
                page = PAGE_SYMBOL;
            } else if (cls == InputType.TYPE_CLASS_TEXT) {
                boolean secretOrAddress = var == InputType.TYPE_TEXT_VARIATION_PASSWORD
                        || var == InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD
                        || var == InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
                        || var == InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS
                        || var == InputType.TYPE_TEXT_VARIATION_WEB_EMAIL_ADDRESS
                        || var == InputType.TYPE_TEXT_VARIATION_URI;
                if (secretOrAddress) {
                    english = true;
                } else {
                    // 普通文本/多行文本：英文模式下句首自动大写
                    autoCap = true;
                }
            }
        }
        rebuildKeyboard();
    }

    @Override
    public void onFinishInput() {
        super.onFinishInput();
        clearAll();
    }

    @Override
    public boolean onKeyDown(int keyCode, KeyEvent event) {
        if (event.isCtrlPressed() || event.isAltPressed() || event.isMetaPressed()) {
            return super.onKeyDown(keyCode, event);
        }
        int uc = event.getUnicodeChar();
        if (uc >= 'a' && uc <= 'z') {
            onLetter((char) uc);
            return true;
        }
        if (uc >= 'A' && uc <= 'Z') {
            onLetter((char) (uc - 'A' + 'a'));
            return true;
        }
        if (keyCode == KeyEvent.KEYCODE_APOSTROPHE) {
            if (!english) {
                onLetter('\'');
            }
            return true;
        }
        if (keyCode == KeyEvent.KEYCODE_DEL) {
            if (shift) {
                deleteSegment();
            } else {
                doBackspace();
            }
            return true;
        }
        if (keyCode == KeyEvent.KEYCODE_SPACE) {
            doSpace();
            return true;
        }
        if (keyCode == KeyEvent.KEYCODE_ENTER || keyCode == KeyEvent.KEYCODE_NUMPAD_ENTER) {
            doEnter();
            return true;
        }
        if (keyCode == KeyEvent.KEYCODE_ESCAPE) {
            clearAll();
            return true;
        }
        return super.onKeyDown(keyCode, event);
    }

    // ---------- 候选条 / 工具条 / 拼音显示 ----------

    private TextView makeChip(String label, boolean highlight, View.OnClickListener onClick) {
        TextView tv = new TextView(this);
        tv.setText(label);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, highlight ? 19 : 18);
        tv.setSingleLine(true);
        tv.setGravity(Gravity.CENTER);
        tv.setPadding(dp(13), 0, dp(13), 0);
        tv.setTextColor(highlight ? C_CAND_FIRST : C_TEXT);
        if (highlight) {
            tv.setTypeface(null, Typeface.BOLD);
        }
        tv.setOnClickListener(onClick);
        return tv;
    }

    private TextView makeToolChip(String label, View.OnClickListener onClick) {
        TextView tv = new TextView(this);
        tv.setText(label);
        tv.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        tv.setTextColor(C_TEXT_MUTED);
        tv.setGravity(Gravity.CENTER);
        tv.setPadding(dp(10), 0, dp(10), 0);
        tv.setOnClickListener(onClick);
        tv.setLayoutParams(new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.MATCH_PARENT));
        return tv;
    }

    private TextView makeCandidateChip(final int idx, String label, boolean highlight) {
        TextView tv = makeChip(label, highlight, new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                pick(idx);
            }
        });
        tv.setLayoutParams(new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.MATCH_PARENT));
        tv.setOnLongClickListener(new View.OnLongClickListener() {
            @Override
            public boolean onLongClick(View v) {
                v.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
                if (idx < candidates.size()) {
                    actionIdx = idx;
                    actionText = candidates.get(idx);
                    refreshUi();
                }
                return true;
            }
        });
        return tv;
    }

    private void addToolChip(String label, View.OnClickListener onClick) {
        candidateBar.addView(makeToolChip(label, onClick));
    }

    private void refreshUi() {
        if (candidateBar == null) {
            return;
        }
        candidateBar.removeAllViews();
        if (!ready) {
            TextView t = new TextView(this);
            t.setText(initMsg);
            t.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            t.setTextColor(Color.rgb(170, 40, 40));
            t.setPadding(dp(12), 0, dp(12), 0);
            t.setGravity(Gravity.CENTER_VERTICAL);
            candidateBar.addView(t);
        } else if (actionIdx >= 0 && actionIdx < candidates.size() && !clipPending) {
            // 长按候选后的操作条：固定到首位 / 删除该候选 / 取消
            final int idx = actionIdx;
            TextView pin = makeToolChip("📌 固定「" + actionText + "」", new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    actionIdx = -1;
                    if (ready) {
                        applyState(LocalIme.nativePin(idx));
                    } else {
                        refreshUi();
                    }
                }
            });
            pin.setTextColor(C_CAND_FIRST);
            candidateBar.addView(pin);
            addToolChip("🗑 删除", new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    actionIdx = -1;
                    if (ready) {
                        applyState(LocalIme.nativeDeleteCandidate(idx));
                    } else {
                        refreshUi();
                    }
                }
            });
            addToolChip("取消", new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    actionIdx = -1;
                    actionText = "";
                    refreshUi();
                }
            });
        } else if (clipPending) {
            final TextView chip = makeChip("📋 " + clipText, false, new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    pick(0);
                }
            });
            candidateBar.addView(chip);
            TextView close = makeChip("✕", false, new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    clipPending = false;
                    clipText = "";
                    refreshUi();
                }
            });
            candidateBar.addView(close);
        } else if (!candidates.isEmpty()) {
            final int total = candidates.size();
            final int pageCount = (total + PAGE_SIZE - 1) / PAGE_SIZE;
            if (candPage >= pageCount) {
                candPage = pageCount - 1;
            }
            if (candPage < 0) {
                candPage = 0;
            }
            if (candExpanded) {
                addToolChip("全部 " + total + " 个候选", new View.OnClickListener() {
                    @Override
                    public void onClick(View v) {
                        candExpanded = false;
                        rebuildKeyboard();
                        refreshUi();
                    }
                });
                addToolChip("收起 ▴", new View.OnClickListener() {
                    @Override
                    public void onClick(View v) {
                        candExpanded = false;
                        rebuildKeyboard();
                        refreshUi();
                    }
                });
            } else {
                if (pageCount > 1 && candPage > 0) {
                    addToolChip("‹", new View.OnClickListener() {
                        @Override
                        public void onClick(View v) {
                            candPage--;
                            refreshUi();
                        }
                    });
                }
                int start = candPage * PAGE_SIZE;
                int end = Math.min(total, start + PAGE_SIZE);
                for (int i = start; i < end; i++) {
                    candidateBar.addView(makeCandidateChip(i, candidates.get(i), i == 0));
                }
                if (pageCount > 1 && candPage < pageCount - 1) {
                    addToolChip("›", new View.OnClickListener() {
                        @Override
                        public void onClick(View v) {
                            candPage++;
                            refreshUi();
                        }
                    });
                }
                addToolChip("▾ 全部", new View.OnClickListener() {
                    @Override
                    public void onClick(View v) {
                        candExpanded = true;
                        rebuildKeyboard();
                        refreshUi();
                    }
                });
            }
        } else {
            // 工具条（Gboard 工具栏 / 微信输入法顶栏）：表情、剪贴板、符号
            addToolChip("表情", new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    page = page == PAGE_EMOJI ? PAGE_ALPHA : PAGE_EMOJI;
                    rebuildKeyboard();
                }
            });
            addToolChip("剪贴板", new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    openClipboard();
                }
            });
            addToolChip("符号", new View.OnClickListener() {
                @Override
                public void onClick(View v) {
                    page = page == PAGE_SYMBOL ? PAGE_ALPHA : PAGE_SYMBOL;
                    rebuildKeyboard();
                }
            });
            TextView hint = new TextView(this);
            hint.setText(initMsg);
            hint.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
            hint.setTextColor(C_TEXT_MUTED);
            hint.setPadding(dp(8), 0, dp(4), 0);
            hint.setGravity(Gravity.CENTER_VERTICAL);
            candidateBar.addView(hint);
        }
        if (preeditView != null) {
            if (!ready) {
                preeditView.setText("未就绪");
            } else if (!preedit.isEmpty()) {
                preeditView.setText(preedit);
            } else {
                preeditView.setText(english ? "英文" : "中文");
            }
        }
    }
}