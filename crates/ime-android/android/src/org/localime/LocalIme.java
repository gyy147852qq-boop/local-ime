package org.localime;

/** Rust 内核（libime_android.so）的 JNI 声明，实现见 crates/ime-android/src/lib.rs。 */
public final class LocalIme {
    static {
        System.loadLibrary("ime_android");
    }

    public static native boolean nativeInit(String dataDir, String userFile);

    public static native String nativeLastError();

    public static native boolean nativeRerankerEnabled();

    /** 输入一个拼音字符，返回状态串（第 1 行组字拼音，其后每行一个候选）。 */
    public static native String nativeKey(int codepoint);

    public static native String nativeBackspace();

    public static native String nativeClear();

    /** 选中第 index 个候选（没有候选时把原始拼音上屏），返回上屏文本。 */
    public static native String nativePick(int index);

    /** 把第 index 个候选固定到当前键的首位，返回新的状态串。 */
    public static native String nativePin(int index);

    /** 删除第 index 个候选（以后不再出现），返回新的状态串。 */
    public static native String nativeDeleteCandidate(int index);

    public static native String nativeState();

    private LocalIme() {}
}