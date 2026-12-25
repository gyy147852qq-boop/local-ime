package org.localime;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.provider.Settings;
import android.text.InputType;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.InputMethodManager;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** 设置/测试页：启用输入法、切换输入法、试用输入框。 */
public class MainActivity extends Activity {

    private int dp(int v) {
        return (int) TypedValue.applyDimension(
                TypedValue.COMPLEX_UNIT_DIP, v, getResources().getDisplayMetrics());
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);

        int pad = dp(20);
        ScrollView scroll = new ScrollView(this);
        scroll.setBackgroundColor(0xFFFFFFFF);
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(pad, pad, pad, pad);
        scroll.addView(root);

        TextView title = new TextView(this);
        title.setText("本地拼音输入法（离线）");
        title.setTextSize(TypedValue.COMPLEX_UNIT_SP, 24);
        title.setTextColor(0xFF1E1E1E);
        root.addView(title);

        TextView desc = new TextView(this);
        desc.setText("Rust 内核（ime-core）+ 4M 输入法专用重排模型，词典、模型、词频全部保存在本机应用私有目录，不联网、不上传任何输入内容。");
        desc.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        desc.setTextColor(0xFF555555);
        desc.setPadding(0, dp(8), 0, dp(16));
        root.addView(desc);

        Button enableBtn = new Button(this);
        enableBtn.setText("1. 打开系统输入法设置（启用「本地拼音」）");
        enableBtn.setAllCaps(false);
        enableBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                startActivity(new Intent(Settings.ACTION_INPUT_METHOD_SETTINGS));
            }
        });
        root.addView(enableBtn);

        Button switchBtn = new Button(this);
        switchBtn.setText("2. 选择输入法（切到「本地拼音」）");
        switchBtn.setAllCaps(false);
        switchBtn.setOnClickListener(new View.OnClickListener() {
            @Override
            public void onClick(View v) {
                InputMethodManager imm = (InputMethodManager) getSystemService(Context.INPUT_METHOD_SERVICE);
                if (imm != null) {
                    imm.showInputMethodPicker();
                }
            }
        });
        root.addView(switchBtn);

        TextView tip = new TextView(this);
        tip.setText("3. 在下面输入框里打字试用（例如输入 nihao，点候选或按空格上屏）：");
        tip.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        tip.setTextColor(0xFF555555);
        tip.setPadding(0, dp(16), 0, dp(8));
        root.addView(tip);

        EditText edit = new EditText(this);
        edit.setHint("在这里试打拼音…");
        edit.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        edit.setMinLines(3);
        edit.setGravity(Gravity.TOP | Gravity.START);
        root.addView(edit, new LinearLayout.LayoutParams(
                ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        TextView note = new TextView(this);
        note.setText("数据位置：" + getFilesDir().getAbsolutePath() + "\n词典：data/lexicon.bin\n模型：data/sentence-model-4m.safetensors\n用户词频：user_model.json\n\n本应用没有申请联网权限（INTERNET），可离线使用。");
        note.setTextSize(TypedValue.COMPLEX_UNIT_SP, 12);
        note.setTextColor(0xFF777777);
        note.setPadding(0, dp(16), 0, 0);
        root.addView(note);

        setContentView(scroll);
    }
}