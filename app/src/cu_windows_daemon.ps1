# Vouy Persistent Windows Computer Use Daemon (Win32 + UIAutomation + Layered Blue Overlay)
# Runs hidden via stdin/stdout JSON-lines with zero console windows.
$ErrorActionPreference = "SilentlyContinue"
[Console]::InputEncoding = [System.Text.Encoding]::UTF8
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

Add-Type @"
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;

public static class VouyWin32 {
    [StructLayout(LayoutKind.Sequential)]
    public struct RECT { public int Left, Top, Right, Bottom; }

    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);

    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowText(IntPtr hWnd, StringBuilder sb, int maxCount);
    [DllImport("user32.dll")] public static extern int GetWindowTextLength(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hWnd, int nCmdShow);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr hWnd, int X, int Y, int nWidth, int nHeight, bool bRepaint);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int X, int Y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint dwFlags, int dx, int dy, int dwData, UIntPtr dwExtraInfo);
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);

    public const uint MOUSEEVENTF_LEFTDOWN = 0x0002;
    public const uint MOUSEEVENTF_LEFTUP = 0x0004;
    public const uint MOUSEEVENTF_RIGHTDOWN = 0x0008;
    public const uint MOUSEEVENTF_RIGHTUP = 0x0010;
    public const uint MOUSEEVENTF_MIDDLEDOWN = 0x0020;
    public const uint MOUSEEVENTF_MIDDLEUP = 0x0040;
    public const uint MOUSEEVENTF_WHEEL = 0x0800;
    public const uint MOUSEEVENTF_HWHEEL = 0x1000;
    public const uint WM_CLOSE = 0x0010;

    [StructLayout(LayoutKind.Sequential)]
    public struct KEYBDINPUT { public ushort wVk; public ushort wScan; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Sequential)]
    public struct MOUSEINPUT { public int dx; public int dy; public uint mouseData; public uint dwFlags; public uint time; public IntPtr dwExtraInfo; }
    [StructLayout(LayoutKind.Explicit)]
    public struct INPUTUNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)]
    public struct INPUT { public uint type; public INPUTUNION u; }
    [DllImport("user32.dll", SetLastError = true)] public static extern uint SendInput(uint nInputs, INPUT[] pInputs, int cbSize);

    private static INPUT Key(ushort vk, char ch, bool up) {
        var i = new INPUT();
        i.type = 1;
        i.u.ki.wVk = vk;
        i.u.ki.wScan = vk == 0 ? (ushort)ch : (ushort)0;
        i.u.ki.dwFlags = (vk == 0 ? 4u : 0u) | (up ? 2u : 0u);
        return i;
    }

    // Types any text. The clipboard is not touched.
    public static bool TypeText(string text) {
        foreach (string part in Parts(text.Replace("\r\n", "\n"), 40)) {
            var keys = new List<INPUT>();
            foreach (char c in part) {
                ushort vk = c == '\n' ? (ushort)0x0D : c == '\t' ? (ushort)0x09 : (ushort)0;
                keys.Add(Key(vk, c, false));
                keys.Add(Key(vk, c, true));
            }
            var all = keys.ToArray();
            if (SendInput((uint)all.Length, all, Marshal.SizeOf(typeof(INPUT))) != all.Length) return false;
            Thread.Sleep(4);
        }
        return true;
    }

    private static IEnumerable<string> Parts(string text, int size) {
        for (int i = 0; i < text.Length; i += size) yield return text.Substring(i, Math.Min(size, text.Length - i));
    }

    private static string AppOf(IntPtr h) {
        uint pid;
        GetWindowThreadProcessId(h, out pid);
        try { return System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch { return ""; }
    }

    private static bool IsVouy(IntPtr h) { return AppOf(h).StartsWith("vouy", StringComparison.OrdinalIgnoreCase); }

    // The window to work in: the one in front, or the one behind Vouy.
    public static IntPtr Target() {
        IntPtr fg = GetForegroundWindow();
        if (fg != IntPtr.Zero && !IsVouy(fg)) return fg;
        foreach (var w in ListWindows()) {
            var h = new IntPtr((long)w["hwnd"]);
            if (!IsVouy(h) && !IsIconic(h)) return h;
        }
        return fg;
    }

    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hWnd);

    // Keys and clicks must land in that window, not in Vouy.
    public static void MakeReady() {
        IntPtr fg = GetForegroundWindow();
        if (fg != IntPtr.Zero && !IsVouy(fg)) return;
        IntPtr to = Target();
        if (to == IntPtr.Zero || to == fg) return;
        // Windows lets a program change the front window only right after input.
        keybd_event(0x12, 0, 0, UIntPtr.Zero);
        SetForegroundWindow(to);
        keybd_event(0x12, 0, 2, UIntPtr.Zero);
        for (int i = 0; i < 20 && GetForegroundWindow() != to; i++) Thread.Sleep(15);
    }

    public static List<Dictionary<string, object>> ListWindows() {
        var list = new List<Dictionary<string, object>>();
        IntPtr fg = GetForegroundWindow();
        EnumWindows((hWnd, lParam) => {
            if (!IsWindowVisible(hWnd)) return true;
            int len = GetWindowTextLength(hWnd);
            if (len <= 0) return true;
            var sb = new StringBuilder(len + 1);
            GetWindowText(hWnd, sb, sb.Capacity);
            string title = sb.ToString().Trim();
            if (string.IsNullOrEmpty(title) || title == "Vouy Computer Use Overlay") return true;
            RECT r;
            GetWindowRect(hWnd, out r);
            if ((r.Right - r.Left) < 40 || (r.Bottom - r.Top) < 30) return true;
            uint pid;
            GetWindowThreadProcessId(hWnd, out pid);
            string app = "";
            try { app = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch {}
            list.Add(new Dictionary<string, object> {
                { "hwnd", hWnd.ToInt64() },
                { "app", app },
                { "title", title },
                { "active", hWnd == fg },
                { "x", r.Left },
                { "y", r.Top },
                { "w", r.Right - r.Left },
                { "h", r.Bottom - r.Top }
            });
            return true;
        }, IntPtr.Zero);
        return list;
    }

    public static void SmoothMove(int x2, int y2, int steps) {
        Point p = Cursor.Position;
        int x1 = p.X, y1 = p.Y;
        if (steps < 1) { SetCursorPos(x2, y2); return; }
        for (int i = 1; i <= steps; i++) {
            double t = (double)i / steps;
            double e = 1.0 - Math.Pow(1.0 - t, 3.0);
            SetCursorPos((int)(x1 + (x2 - x1) * e), (int)(y1 + (y2 - y1) * e));
            Thread.Sleep(6);
        }
    }
}

public class VouyBlueOverlay : Form {
    private float _alpha = 0f;
    private float _targetAlpha = 0f;
    private float _cx = 300f, _cy = 180f, _tx = 300f, _ty = 180f;
    private string _status = "Vouy";
    private string _pill = "";
    private DateTime _pillUntil = DateTime.MinValue;
    private RectangleF _callout = RectangleF.Empty;
    private string _calloutLabel = "";
    private DateTime _calloutUntil = DateTime.MinValue;
    private DateTime _lastAction = DateTime.MinValue;
    private double _pulse = 0.0;
    private System.Windows.Forms.Timer _timer;

    protected override CreateParams CreateParams {
        get {
            CreateParams cp = base.CreateParams;
            cp.ExStyle |= 0x80000 | 0x20 | 0x80 | 0x08000000; // LAYERED | TRANSPARENT | TOOLWINDOW | NOACTIVATE
            return cp;
        }
    }

    public VouyBlueOverlay() {
        this.Text = "Vouy Computer Use Overlay";
        this.FormBorderStyle = FormBorderStyle.None;
        this.ShowInTaskbar = false;
        this.TopMost = true;
        this.DoubleBuffered = true;
        this.BackColor = Color.Magenta;
        this.TransparencyKey = Color.Magenta;
        this.Bounds = Screen.PrimaryScreen.Bounds;
        _timer = new System.Windows.Forms.Timer();
        _timer.Interval = 16;
        _timer.Tick += (s, e) => TickAnim();
    }

    public void Send(string op, double x, double y, string status, string text, double w, double h) {
        if (this.InvokeRequired) {
            this.BeginInvoke((Action)(() => Send(op, x, y, status, text, w, h)));
            return;
        }
        if (op == "hide") {
            _targetAlpha = 0f;
            _pill = "";
            _callout = RectangleF.Empty;
            _calloutUntil = DateTime.MinValue;
            if (!_timer.Enabled) _timer.Start();
            return;
        }
        _targetAlpha = 1f;
        _lastAction = DateTime.UtcNow;
        _pulse = 1.0;
        if (!string.IsNullOrEmpty(status)) _status = status.Length > 44 ? status.Substring(0, 44) : status;
        if (x >= 0 && y >= 0) {
            _tx = (float)x; _ty = (float)y;
        }
        if (op == "pill" && !string.IsNullOrEmpty(text)) {
            _pill = text; _pillUntil = DateTime.UtcNow.AddSeconds(5.5);
        }
        if ((op == "callout" || op == "highlight" || op == "point") && x >= 0 && y >= 0) {
            _callout = new RectangleF((float)x, (float)y, (float)Math.Max(0, w), (float)Math.Max(0, h));
            _calloutLabel = !string.IsNullOrEmpty(text) ? text : _status;
            _calloutUntil = DateTime.UtcNow.AddSeconds(6.0);
        }
        if (!this.Visible) {
            this.Bounds = Screen.PrimaryScreen.Bounds;
            this.Show();
        }
        if (!_timer.Enabled) _timer.Start();
        this.Invalidate();
    }

    private static GraphicsPath Pill(float x, float y, float w, float h) {
        var p = new GraphicsPath();
        p.AddArc(x, y, h, h, 90, 180);
        p.AddArc(x + w - h, y, h, h, 270, 180);
        p.CloseFigure();
        return p;
    }

    // Off the screen while a picture is taken, so the model never sees it.
    public void SetCapturing(bool on) {
        if (this.InvokeRequired) {
            this.Invoke((Action)(() => SetCapturing(on)));
            return;
        }
        if (on) this.Hide();
        else if (_targetAlpha > 0f) this.Show();
    }

    private void TickAnim() {
        if (_targetAlpha > 0f && (DateTime.UtcNow - _lastAction).TotalSeconds > 11.0) _targetAlpha = 0f;
        _alpha += (_targetAlpha - _alpha) * 0.16f;
        this.Opacity = Math.Min(1.0, _alpha * 0.92);
        _cx += (_tx - _cx) * 0.24f;
        _cy += (_ty - _cy) * 0.24f;
        _pulse = Math.Max(0.0, _pulse - 0.04);
        if (_alpha < 0.02f && _targetAlpha == 0f) {
            _timer.Stop();
            this.Hide();
            return;
        }
        this.Invalidate();
    }

    protected override void OnPaint(PaintEventArgs e) {
        if (_alpha < 0.02f) return;
        Graphics g = e.Graphics;
        g.SmoothingMode = SmoothingMode.AntiAlias;
        int w = this.Width, h = this.Height;

        Color blueSky = Color.FromArgb(255, 125, 211, 252);

        // Optional Sky-style callout box
        if (DateTime.UtcNow < _calloutUntil) {
            using (var pen = new Pen(Color.FromArgb(255, 47, 110, 245), 3f)) {
                if (_callout.Width > 4 && _callout.Height > 4)
                    g.DrawRectangle(pen, _callout.X, _callout.Y, _callout.Width, _callout.Height);
                else
                    g.DrawEllipse(pen, _callout.X - 18, _callout.Y - 18, 36, 36);
            }
        }

        // Sky-style top-center pill
        if (!string.IsNullOrEmpty(_pill) && DateTime.UtcNow < _pillUntil) {
            using (var font = new Font("Segoe UI", 10f, FontStyle.Bold)) {
                SizeF sz = g.MeasureString(_pill, font);
                float bw = sz.Width + 36f, bh = sz.Height + 14f;
                float px = (w - bw) / 2f, py = 20f;
                using (var bg = new SolidBrush(Color.FromArgb(255, 248, 252, 255)))
                using (var rim = new Pen(blueSky, 1.6f))
                using (var dot = new SolidBrush(Color.FromArgb(255, 47, 110, 245)))
                using (var fg = new SolidBrush(Color.FromArgb(255, 15, 23, 42))) {
                    g.FillRectangle(bg, px, py, bw, bh);
                    g.DrawRectangle(rim, px, py, bw, bh);
                    g.FillEllipse(dot, px + 11f, py + bh / 2f - 4f, 8f, 8f);
                    g.DrawString(_pill, font, fg, px + 24f, py + 6f);
                }
            }
        }

        // A soft rounded arrow with a white edge. The edge is drawn without smoothing,
        // because the see-through color of this window would show in it.
        Color blue = Color.FromArgb(255, 47, 110, 245);
        g.TranslateTransform(_cx, _cy);
        PointF[] arrow = { new PointF(5.5f, 5.5f), new PointF(22f, 11.5f), new PointF(14.5f, 14.5f), new PointF(11.5f, 22f) };
        using (var white = new Pen(Color.White, 13f) { LineJoin = LineJoin.Round })
        using (var inner = new Pen(blue, 7.5f) { LineJoin = LineJoin.Round })
        using (var brush = new SolidBrush(blue)) {
            g.SmoothingMode = SmoothingMode.None;
            g.DrawPolygon(white, arrow);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.DrawPolygon(inner, arrow);
            g.FillPolygon(brush, arrow);
        }
        if (string.IsNullOrEmpty(_status)) return;
        using (var font = new Font("Segoe UI", 12f, FontStyle.Bold, GraphicsUnit.Pixel)) {
            float bh = 24f, bw = 22f + g.MeasureString(_status, font).Width;
            float bx = _cx + 26f + bw > w - 8 ? -bw - 6f : 26f;
            float by = _cy + 24f + bh > h - 8 ? -bh - 8f : 24f;
            using (var pill = Pill(bx, by, bw, bh))
            using (var bg = new SolidBrush(blue))
            using (var fg = new SolidBrush(Color.White)) {
                g.SmoothingMode = SmoothingMode.None;
                g.FillPath(bg, pill);
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.DrawString(_status, font, fg, bx + 11f, by + 4f);
            }
        }
    }
}
"@ -ReferencedAssemblies System.Windows.Forms, System.Drawing -ErrorAction Stop

function Test-SafeHttpUrl($u) {
    if ([string]::IsNullOrWhiteSpace($u)) { return $false }
    if ($u -match "[\r\n\t\s]") { return $false }
    return ($u.StartsWith("http://", [System.StringComparison]::OrdinalIgnoreCase) -or $u.StartsWith("https://", [System.StringComparison]::OrdinalIgnoreCase))
}

$script:overlay = $null
$script:overlayReady = New-Object System.Threading.ManualResetEventSlim($false)
$overlayThread = New-Object System.Threading.Thread([System.Threading.ThreadStart]{
    $script:overlay = New-Object VouyBlueOverlay
    $script:overlayReady.Set()
    [System.Windows.Forms.Application]::Run()
})
$overlayThread.SetApartmentState([System.Threading.ApartmentState]::STA)
$overlayThread.IsBackground = $true
$overlayThread.Start()
$script:overlayReady.Wait(2000) | Out-Null

function Resolve-XY($rx, $ry) {
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
    $x = if ($null -ne $rx) { [double]$rx } else { 0.5 }
    $y = if ($null -ne $ry) { [double]$ry } else { 0.5 }
    if ($x -ge 0.0 -and $x -le 1.0 -and $y -ge 0.0 -and $y -le 1.0) {
        return @([int]($b.Left + $x * $b.Width), [int]($b.Top + $y * $b.Height))
    }
    return @([int]$x, [int]$y)
}

function Send-Overlay($op, $x, $y, $status, $text, $w, $h) {
    # What Vouy says it is doing, in the person's language.
    if ($script:doing -and $op -notin @("hide", "pill", "callout", "highlight", "point")) { $status = $script:doing }
    if ($null -ne $script:overlay) {
        $script:overlay.Send($op, $x, $y, $status, $text, $w, $h)
    }
}

function Send-Combo($combo) {
    $c = ($combo.ToString()).ToLower().Trim()
    $map = @{
        "return" = "{ENTER}"; "enter" = "{ENTER}"; "tab" = "{TAB}"; "escape" = "{ESC}"; "esc" = "{ESC}";
        "backspace" = "{BACKSPACE}"; "delete" = "{DELETE}"; "space" = " ";
        "up" = "{UP}"; "down" = "{DOWN}"; "left" = "{LEFT}"; "right" = "{RIGHT}";
        "home" = "{HOME}"; "end" = "{END}"; "pageup" = "{PGUP}"; "pagedown" = "{PGDN}";
        "plus" = "{+}"; "minus" = "-"; "comma" = ","; "period" = "."; "slash" = "/";
        "(" = "{(}"; ")" = "{)}"; "[" = "{[}"; "]" = "{]}"; "{" = "{{}"; "}" = "{}}"; "~" = "{~}"; "%" = "{%}"; "^" = "{^}";
    }
    $parts = $c -split "\+"
    $prefix = ""
    $key = $parts[-1]
    for ($i = 0; $i -lt $parts.Length - 1; $i++) {
        switch ($parts[$i].Trim()) {
            "ctrl" { $prefix += "^" }
            "cmd" { $prefix += "^" }
            "control" { $prefix += "^" }
            "alt" { $prefix += "%" }
            "shift" { $prefix += "+" }
        }
    }
    $k = if ($map.ContainsKey($key)) { $map[$key] } elseif ($key -match "^f([1-9]|1[0-2])$") { "{" + $key.ToUpper() + "}" } else { $key }
    [System.Windows.Forms.SendKeys]::SendWait("$prefix$k")
}

function Read-UIElements($maxItems) {
    $els = @()
    try {
        $fg = [VouyWin32]::GetForegroundWindow()
        $root = [System.Windows.Automation.AutomationElement]::FromHandle($fg)
        if ($null -eq $root) { return $els }
        $cond = [System.Windows.Automation.Condition]::TrueCondition
        $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond)
        for ($i = 0; $i -lt $all.Count -and $els.Count -lt $maxItems; $i++) {
            $el = $all.Item($i)
            $name = $el.Current.Name
            if ([string]::IsNullOrWhiteSpace($name)) { continue }
            $rect = $el.Current.BoundingRectangle
            if ($rect.IsEmpty -or $rect.Width -lt 4 -or $rect.Height -lt 4) { continue }
            $els += @{
                role = $el.Current.ControlType.ProgrammaticName -replace "^ControlType\.", ""
                name = $name.Substring(0, [Math]::Min(80, $name.Length))
                cx = [int]($rect.Left + $rect.Width / 2)
                cy = [int]($rect.Top + $rect.Height / 2)
                w = [int]$rect.Width
                h = [int]$rect.Height
            }
        }
    } catch {}
    return $els
}

$script:handles = @{}
$script:nextHandle = 1

# The window in front with what can be used in it, read in one request.
function Read-Scene {
    $h = [VouyWin32]::Target()
    if ($h -eq [IntPtr]::Zero) { return @{ ok = $true; app = ""; title = ""; elements = @() } }
    $E = [System.Windows.Automation.AutomationElement]
    $T = [System.Windows.Automation.ControlType]
    $root = $E::FromHandle($h)
    $cache = New-Object System.Windows.Automation.CacheRequest
    foreach ($p in @($E::NameProperty, $E::ControlTypeProperty, $E::BoundingRectangleProperty, $E::HasKeyboardFocusProperty, $E::IsPasswordProperty, $E::IsOffscreenProperty, [System.Windows.Automation.ValuePattern]::ValueProperty)) { $cache.Add($p) }
    $kinds = @($T::Button, $T::Edit, $T::Document, $T::Hyperlink, $T::CheckBox, $T::RadioButton, $T::ComboBox, $T::MenuItem, $T::TabItem, $T::ListItem, $T::TreeItem, $T::DataItem, $T::SplitButton, $T::Slider, $T::Text)
    $any = @($kinds | ForEach-Object { New-Object System.Windows.Automation.PropertyCondition($E::ControlTypeProperty, $_) })
    $cond = New-Object System.Windows.Automation.OrCondition([System.Windows.Automation.Condition[]]$any)
    $active = $cache.Activate()
    try { $all = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $cond) } finally { $active.Dispose() }
    if ($script:handles.Count -gt 1500) { $script:handles = @{} }
    $list = New-Object System.Collections.ArrayList
    $texts = 0
    for ($i = 0; $i -lt $all.Count -and $list.Count -lt 220; $i++) {
        $el = $all.Item($i)
        $c = $el.Cached
        if ($c.IsOffscreen) { continue }
        $r = $c.BoundingRectangle
        if ($r.IsEmpty -or $r.Width -lt 4 -or $r.Height -lt 4) { continue }
        $role = $c.ControlType.ProgrammaticName -replace "^ControlType\.", ""
        if ($role -eq "Text") { $texts++; if ($texts -gt 45) { continue } }
        if ($c.IsPassword) { $role = "Password" }
        $name = ("" + $c.Name).Trim()
        if (-not $name -and $role -notin @("Edit", "Document", "Password")) { continue }
        $value = ""
        if ($role -in @("Edit", "Document", "ComboBox")) { $value = "" + $el.GetCachedPropertyValue([System.Windows.Automation.ValuePattern]::ValueProperty) }
        $id = $script:nextHandle; $script:nextHandle++
        $script:handles[$id] = $el
        [void]$list.Add(@{
            role = $role
            name = $name.Substring(0, [Math]::Min(90, $name.Length))
            value = $value.Substring(0, [Math]::Min(90, $value.Length))
            focused = [bool]$c.HasKeyboardFocus
            cx = [int]($r.Left + $r.Width / 2)
            cy = [int]($r.Top + $r.Height / 2)
            handle = $id
        })
    }
    $win = [VouyWin32]::ListWindows() | Where-Object { $_["hwnd"] -eq $h.ToInt64() } | Select-Object -First 1
    return @{ ok = $true; app = "" + $win["app"]; title = "" + $win["title"]; elements = @($list) }
}

# Presses a control without the mouse. False when it has to be a real click.
function Press-Handle($id) {
    $el = $script:handles[[int]$id]
    if ($null -eq $el) { return $false }
    try {
        $p = $null
        if ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$p)) { $p.Invoke(); return $true }
    } catch {}
    return $false
}

$script:startApps = $null
function Find-App($name) {
    if ($null -eq $script:startApps) { $script:startApps = @(Get-StartApps) }
    $hit = $script:startApps | Where-Object { $_.Name -eq $name } | Select-Object -First 1
    if ($null -eq $hit) { $hit = $script:startApps | Where-Object { $_.Name -like ([System.Management.Automation.WildcardPattern]::Escape($name) + "*") } | Select-Object -First 1 }
    return $hit
}

function Handle-Request($req) {
    $script:doing = "" + $req.label
    $action = ("" + $req.action).ToLower().Trim()
    $b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds

    if ($action -eq "scene") { return Read-Scene }
    if ($action -eq "mouse") {
        $at = [System.Windows.Forms.Cursor]::Position
        return @{ ok = $true; x = $at.X; y = $at.Y }
    }
    if ($action -eq "has_app") {
        $name = ("" + $req.app).Trim()
        return @{ ok = [bool]($name -and ($null -ne (Find-App $name))) }
    }
    if ($action -in @("click", "double_click", "right_click", "middle_click", "drag", "type", "key", "scroll")) { [VouyWin32]::MakeReady() }
    if ($action -eq "hide_overlay") {
        Send-Overlay "hide" -1 -1 "" "" 0 0
        return @{ ok = $true }
    }
    if ($action -eq "pill") {
        Send-Overlay "pill" -1 -1 "Vouy" ("" + $req.text) 0 0
        return @{ ok = $true; shown = "pill" }
    }
    if ($action -in @("callout", "highlight", "point")) {
        $xy = Resolve-XY $req.x $req.y
        $bw = if ($null -ne $req.w) { [double]$req.w } else { 0 }
        $bh = if ($null -ne $req.h) { [double]$req.h } else { 0 }
        if ($bw -gt 0 -and $bw -le 1) { $bw *= $b.Width }
        if ($bh -gt 0 -and $bh -le 1) { $bh *= $b.Height }
        Send-Overlay $action $xy[0] $xy[1] "Look here" ("" + $req.text) $bw $bh
        return @{ ok = $true; shown = $action; x = $xy[0]; y = $xy[1] }
    }
    if ($action -in @("inspect_state", "state", "desktop_state")) {
        Send-Overlay "read" -1 -1 "Inspecting" "" 0 0
        $wins = [VouyWin32]::ListWindows()
        $active = $wins | Where-Object { $_["active"] -eq $true } | Select-Object -First 1
        $maxUi = if ($req.max_items) { [int]$req.max_items } else { 30 }
        $ui = Read-UIElements $maxUi
        return @{ ok = $true; screen_width = $b.Width; screen_height = $b.Height; active_window = $active; windows = @($wins | Select-Object -First 18); ui_elements = $ui }
    }
    if ($action -in @("list_windows", "list_apps")) {
        Send-Overlay "read" -1 -1 "Scanning apps" "" 0 0
        $wins = [VouyWin32]::ListWindows()
        $apps = @($wins | ForEach-Object { "$($_['app']): $($_['title'])" })
        return @{ ok = $true; apps = $apps; windows = $wins; screen_width = $b.Width; screen_height = $b.Height }
    }
    if ($action -in @("focus_window", "window_action")) {
        $qApp = ("" + $req.app).Trim().ToLower()
        $qTitle = ("" + $req.title).Trim().ToLower()
        if (-not $qApp -and -not $qTitle) { return @{ ok = $false; error = "Missing app or title" } }
        $op = if ($req.window_op) { ("" + $req.window_op).ToLower() } else { "focus" }
        $label = if ($qApp) { $qApp } else { $qTitle }
        Send-Overlay "focus" -1 -1 "Focus $label" "" 0 0
        $wins = [VouyWin32]::ListWindows()
        $hit = $wins | Where-Object {
            $a = ("" + $_["app"]).ToLower()
            $t = ("" + $_["title"]).ToLower()
            $mApp = (-not $qApp) -or $a.Contains($qApp) -or $t.Contains($qApp)
            $mTitle = (-not $qTitle) -or $t.Contains($qTitle)
            $mApp -and $mTitle
        } | Select-Object -First 1
        if ($null -eq $hit) { return @{ ok = $false; error = "No window matching '$label'" } }
        $hwnd = [IntPtr]([long]$hit["hwnd"])
        switch ($op) {
            "maximize" { [VouyWin32]::ShowWindow($hwnd, 3) | Out-Null }
            "minimize" { [VouyWin32]::ShowWindow($hwnd, 6) | Out-Null }
            "close" { [VouyWin32]::PostMessage($hwnd, [VouyWin32]::WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null }
            "move_resize" {
                $bnd = $req.bounds
                [VouyWin32]::MoveWindow($hwnd, [int]$bnd.x, [int]$bnd.y, [int]$bnd.width, [int]$bnd.height, $true) | Out-Null
            }
            default {
                [VouyWin32]::ShowWindow($hwnd, 9) | Out-Null
                [VouyWin32]::SetForegroundWindow($hwnd) | Out-Null
            }
        }
        return @{ ok = $true; window = $hit }
    }
    if ($action -in @("read_ui", "read_screen")) {
        Send-Overlay "read" -1 -1 "Reading UI" "" 0 0
        $maxUi = if ($req.max_items) { [int]$req.max_items } else { 60 }
        $els = Read-UIElements $maxUi
        return @{ ok = $true; count = $els.Count; elements = $els }
    }
    if ($action -eq "click_text") {
        $needle = ("" + $req.text).Trim().ToLower()
        if (-not $needle) { return @{ ok = $false; error = "Missing text" } }
        $els = Read-UIElements 100
        foreach ($el in $els) {
            if (("" + $el.name).ToLower().Contains($needle)) {
                Send-Overlay "click" $el.cx $el.cy $el.name "" 0 0
                [VouyWin32]::SmoothMove($el.cx, $el.cy, 8)
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTDOWN, 0, 0, 0, [UIntPtr]::Zero)
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTUP, 0, 0, 0, [UIntPtr]::Zero)
                return @{ ok = $true; clicked = $el; x = $el.cx; y = $el.cy }
            }
        }
        return @{ ok = $false; error = "Could not find UI element matching '$needle'" }
    }
    if ($action -eq "screenshot") {
        Send-Overlay "screenshot" -1 -1 "Looking" "" 0 0
        $rawW = if ($req.max_width) { [int]$req.max_width } else { 1280 }
        $maxW = [Math]::Max(320, [Math]::Min(3840, $rawW))
        $dir = Join-Path $env:USERPROFILE ".vouy\cache\screen"
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
        $ts = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        $path = Join-Path $dir "screen-$ts.jpg"
        $bmp = New-Object System.Drawing.Bitmap($b.Width, $b.Height)
        $g = [System.Drawing.Graphics]::FromImage($bmp)
        if ($null -ne $script:overlay -and $script:overlay.IsHandleCreated) { $script:overlay.SetCapturing($true); Start-Sleep -Milliseconds 60 }
        try { $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size) }
        finally { if ($null -ne $script:overlay -and $script:overlay.IsHandleCreated) { $script:overlay.SetCapturing($false) } }
        $g.Dispose()
        $outW = $b.Width; $outH = $b.Height
        if ($b.Width -gt $maxW) {
            $outW = $maxW
            $outH = [Math]::Max(1, [int]([double]$b.Height * $maxW / $b.Width))
            $resized = New-Object System.Drawing.Bitmap($outW, $outH)
            $rg = [System.Drawing.Graphics]::FromImage($resized)
            $rg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
            $rg.DrawImage($bmp, 0, 0, $outW, $outH)
            $rg.Dispose(); $bmp.Dispose(); $bmp = $resized
        }
        $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Jpeg)
        $bmp.Dispose()
        Get-ChildItem -Path $dir -Filter "screen-*.jpg" | Sort-Object LastWriteTime -Descending | Select-Object -Skip 12 | Remove-Item -Force -ErrorAction SilentlyContinue
        return @{ ok = $true; path = $path; image_width = $outW; image_height = $outH; screen_width = $b.Width; screen_height = $b.Height }
    }
    if ($action -eq "open_app") {
        $app = ("" + $req.app).Trim()
        if (-not $app) { return @{ ok = $false; error = "Missing app name" } }
        Send-Overlay "open_app" -1 -1 "Open $app" "" 0 0
        $hit = Find-App $app
        if ($null -ne $hit) {
            Start-Process ("shell:AppsFolder\" + $hit.AppID)
            return @{ ok = $true; opened = $hit.Name }
        }
        try { Start-Process -FilePath $app -ErrorAction Stop } catch { return @{ ok = $false; error = "There is no app called '$app'" } }
        return @{ ok = $true; opened = $app }
    }
    if ($action -eq "open_url") {
        $url = ("" + $req.url).Trim()
        if (-not (Test-SafeHttpUrl $url)) { return @{ ok = $false; error = "URL must start with http:// or https://" } }
        Send-Overlay "browser" -1 -1 "Opening URL" "" 0 0
        Start-Process $url
        return @{ ok = $true; opened = $url }
    }
    if ($action -eq "browser") {
        $bop = ("" + $req.browser_action).ToLower().Trim()
        Send-Overlay "browser" -1 -1 "Browser $bop" "" 0 0
        if ($req.browser) {
            $null = Handle-Request @{ action = "focus_window"; app = $req.browser }
            Start-Sleep -Milliseconds 90
        }
        switch ($bop) {
            "open_url" {
                $u = ("" + $req.url).Trim()
                if (-not (Test-SafeHttpUrl $u)) { return @{ ok = $false; error = "URL must start with http:// or https://" } }
                Start-Process $u; return @{ ok = $true; url = $u }
            }
            "new_tab" { Send-Combo "ctrl+t"; return @{ ok = $true } }
            "close_tab" { Send-Combo "ctrl+w"; return @{ ok = $true } }
            "next_tab" { Send-Combo "ctrl+tab"; return @{ ok = $true } }
            "prev_tab" { Send-Combo "ctrl+shift+tab"; return @{ ok = $true } }
            "back" { Send-Combo "alt+left"; return @{ ok = $true } }
            "forward" { Send-Combo "alt+right"; return @{ ok = $true } }
            "refresh" { Send-Combo "ctrl+r"; return @{ ok = $true } }
            "reload" { Send-Combo "ctrl+r"; return @{ ok = $true } }
            "address_bar" {
                Send-Combo "ctrl+l"
                if ($req.url) { Start-Sleep -Milliseconds 60; [void][VouyWin32]::TypeText("" + $req.url); Start-Sleep -Milliseconds 30; Send-Combo "return" }
                return @{ ok = $true; url = $req.url }
            }
            "navigate" {
                Send-Combo "ctrl+l"
                if ($req.url) { Start-Sleep -Milliseconds 60; [void][VouyWin32]::TypeText("" + $req.url); Start-Sleep -Milliseconds 30; Send-Combo "return" }
                return @{ ok = $true; url = $req.url }
            }
            "find" {
                Send-Combo "ctrl+f"
                if ($req.text) { Start-Sleep -Milliseconds 60; [void][VouyWin32]::TypeText("" + $req.text); Send-Combo "return" }
                return @{ ok = $true }
            }
            "scroll_down" { [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_WHEEL, 0, 0, -480, [UIntPtr]::Zero); return @{ ok = $true } }
            "scroll_up" { [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_WHEEL, 0, 0, 480, [UIntPtr]::Zero); return @{ ok = $true } }
            default { return @{ ok = $false; error = "Unknown browser_action: $bop" } }
        }
    }
    if ($action -in @("move", "click", "double_click", "right_click", "middle_click")) {
        $xy = Resolve-XY $req.x $req.y
        Send-Overlay $action $xy[0] $xy[1] $action "" 0 0
        if ($action -eq "click" -and $req.handle -and (Press-Handle $req.handle)) { return @{ ok = $true; x = $xy[0]; y = $xy[1] } }
        [VouyWin32]::SmoothMove($xy[0], $xy[1], 8)
        switch ($action) {
            "click" {
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTDOWN, 0, 0, 0, [UIntPtr]::Zero)
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTUP, 0, 0, 0, [UIntPtr]::Zero)
            }
            "double_click" {
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTDOWN, 0, 0, 0, [UIntPtr]::Zero)
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTUP, 0, 0, 0, [UIntPtr]::Zero)
                Start-Sleep -Milliseconds 45
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTDOWN, 0, 0, 0, [UIntPtr]::Zero)
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTUP, 0, 0, 0, [UIntPtr]::Zero)
            }
            "right_click" {
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_RIGHTDOWN, 0, 0, 0, [UIntPtr]::Zero)
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_RIGHTUP, 0, 0, 0, [UIntPtr]::Zero)
            }
            "middle_click" {
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_MIDDLEDOWN, 0, 0, 0, [UIntPtr]::Zero)
                [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_MIDDLEUP, 0, 0, 0, [UIntPtr]::Zero)
            }
        }
        return @{ ok = $true; x = $xy[0]; y = $xy[1] }
    }
    if ($action -eq "drag") {
        $p1 = Resolve-XY $req.x $req.y
        $p2 = Resolve-XY $req.to_x $req.to_y
        Send-Overlay "drag" $p1[0] $p1[1] "Dragging" "" 0 0
        [VouyWin32]::SmoothMove($p1[0], $p1[1], 6)
        [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTDOWN, 0, 0, 0, [UIntPtr]::Zero)
        [VouyWin32]::SmoothMove($p2[0], $p2[1], 14)
        [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_LEFTUP, 0, 0, 0, [UIntPtr]::Zero)
        Send-Overlay "move" $p2[0] $p2[1] "Dropped" "" 0 0
        return @{ ok = $true; from = $p1; to = $p2 }
    }
    if ($action -eq "type") {
        $txt = "" + $req.text
        Send-Overlay "type" -1 -1 "Typing" "" 0 0
        if ($txt.Length -gt 0 -and -not [VouyWin32]::TypeText($txt)) { return @{ ok = $false; error = "Windows did not let Vouy type here" } }
        return @{ ok = $true }
    }
    if ($action -eq "key") {
        $combo = "" + $(if ($req.combo) { $req.combo } else { $req.text })
        Send-Overlay "key" -1 -1 "Key $combo" "" 0 0
        Send-Combo $combo
        return @{ ok = $true }
    }
    if ($action -eq "scroll") {
        $dy = if ($null -ne $req.dy) { [int]$req.dy } else { -360 }
        Send-Overlay "scroll" -1 -1 "Scrolling" "" 0 0
        if ($null -ne $req.x -and $null -ne $req.y) {
            $xy = Resolve-XY $req.x $req.y
            [VouyWin32]::SmoothMove($xy[0], $xy[1], 4)
        }
        [VouyWin32]::mouse_event([VouyWin32]::MOUSEEVENTF_WHEEL, 0, 0, $dy, [UIntPtr]::Zero)
        return @{ ok = $true }
    }
    if ($action -eq "clipboard_get") {
        return @{ ok = $true; text = [System.Windows.Forms.Clipboard]::GetText() }
    }
    if ($action -eq "clipboard_set") {
        $txt = "" + $req.text
        if ([string]::IsNullOrEmpty($txt)) {
            [System.Windows.Forms.Clipboard]::Clear()
        } else {
            [System.Windows.Forms.Clipboard]::SetText($txt)
        }
        return @{ ok = $true }
    }
    if ($action -eq "wait") {
        $ms = [Math]::Max(10, [Math]::Min(10000, [int]$(if ($req.ms) { $req.ms } else { 300 })))
        Start-Sleep -Milliseconds $ms
        return @{ ok = $true; waited_ms = $ms }
    }
    return @{ ok = $false; error = "Unknown Windows computer_use action: $action" }
}

while ($null -ne ($line = [Console]::In.ReadLine())) {
    if ([string]::IsNullOrWhiteSpace($line)) { continue }
    try {
        $req = $line | ConvertFrom-Json
        $res = Handle-Request $req
    } catch {
        $res = @{ ok = $false; error = $_.Exception.Message }
    }
    [Console]::Out.WriteLine(($res | ConvertTo-Json -Compress -Depth 6))
    [Console]::Out.Flush()
}
