package fr.privahost.privanas;

import java.awt.*;
import java.awt.event.FocusEvent;
import java.awt.event.FocusListener;
import java.awt.geom.Arc2D;
import java.awt.geom.Ellipse2D;
import java.awt.geom.Line2D;
import java.awt.geom.Path2D;
import java.awt.geom.Point2D;
import java.awt.geom.Rectangle2D;
import java.awt.geom.RoundRectangle2D;
import java.util.Arrays;
import java.util.HashSet;
import java.util.Locale;
import java.util.Set;
import javax.swing.*;
import javax.swing.border.AbstractBorder;
import javax.swing.border.Border;
import javax.swing.border.CompoundBorder;
import javax.swing.border.EmptyBorder;
import javax.swing.border.LineBorder;
import javax.swing.border.MatteBorder;
import javax.swing.plaf.BorderUIResource;
import javax.swing.plaf.ColorUIResource;
import javax.swing.plaf.ComponentUI;
import javax.swing.plaf.FontUIResource;
import javax.swing.plaf.InsetsUIResource;
import javax.swing.plaf.UIResource;
import javax.swing.plaf.basic.BasicButtonUI;
import javax.swing.plaf.basic.BasicComboBoxUI;
import javax.swing.plaf.basic.BasicGraphicsUtils;
import javax.swing.plaf.basic.BasicPasswordFieldUI;
import javax.swing.plaf.basic.BasicProgressBarUI;
import javax.swing.plaf.basic.BasicScrollBarUI;
import javax.swing.plaf.basic.BasicSeparatorUI;
import javax.swing.plaf.basic.BasicTextFieldUI;
import javax.swing.plaf.basic.BasicToggleButtonUI;
import javax.swing.plaf.metal.DefaultMetalTheme;
import javax.swing.plaf.metal.MetalLookAndFeel;
import javax.swing.text.JTextComponent;
import javax.swing.text.StyleContext;

/**
 * Thème sombre PrivaNAS (mêmes couleurs que l'interface web) pour Swing.
 *
 * Base Metal avec un MetalTheme sombre (le thème « classique », donc sans les dégradés Ocean),
 * et des UI Basic peintes à la main pour les boutons, champs, listes déroulantes, barres de
 * défilement, barres de progression et séparateurs. Uniquement la bibliothèque standard.
 */
public final class Theme {

    private Theme() {
    }

    /* ================================================================== */
    /* Palette (privanas/web/style.css)                                    */
    /* ================================================================== */

    public static final Color BG = new Color(0x070A11);
    public static final Color SURFACE = new Color(0x0C1118);
    public static final Color SURFACE_2 = new Color(0x121A26);
    public static final Color SURFACE_3 = new Color(0x1A2432);
    public static final Color INK = new Color(0xE8EEF9);
    public static final Color INK_SOFT = new Color(0x8C99AE);
    public static final Color INK_FAINT = new Color(0x747F93);
    public static final Color LINE = new Color(0x1B2432);
    public static final Color LINE_STRONG = new Color(0x2A3647);
    public static final Color LINE_HOVER = new Color(0x36445A);
    public static final Color ACCENT = new Color(0x4C86FF);
    public static final Color ACCENT_HOVER = new Color(0x6597FF);
    public static final Color ACCENT_INK = new Color(0x050810);
    public static final Color OK = new Color(0x21D3A8);
    public static final Color WARN = new Color(0xF0A33C);
    public static final Color DANGER = new Color(0xFF5C6C);

    /** Équivalents des couleurs translucides du web (--accent-soft, --accent-line…). */
    public static final Color ACCENT_SOFT = new Color(76, 134, 255, 33);
    public static final Color ACCENT_LINE = new Color(76, 134, 255, 87);
    public static final Color DANGER_SOFT = new Color(255, 92, 108, 30);
    public static final Color DANGER_LINE = new Color(255, 92, 108, 92);

    /** Sélection « accent translucide », précalculée sur les fonds opaques. */
    public static final Color SELECTION = blend(ACCENT, SURFACE, 0.20f);
    public static final Color SELECTION_ON_2 = blend(ACCENT, SURFACE_2, 0.24f);
    public static final Color TEXT_SELECTION = blend(ACCENT, SURFACE_2, 0.40f);

    /** Propriété client : variante d'un bouton (PRIMARY, SECONDARY, GHOST, DANGER_BTN). */
    public static final String VARIANT = "privanas.variant";
    public static final String PRIMARY = "primary";
    public static final String SECONDARY = "secondary";
    public static final String GHOST = "ghost";
    public static final String DANGER_BTN = "danger";
    /** Propriété client : rayon (en px) d'un bouton ou d'un champ. */
    public static final String RADIUS = "privanas.radius";
    /** Propriété client : texte d'exemple d'un champ vide (même nom que FlatLaf). */
    public static final String PLACEHOLDER = "JTextField.placeholderText";

    public static Color blend(Color a, Color b, float t) {
        return new Color(Math.round(a.getRed() * t + b.getRed() * (1 - t)), Math.round(a.getGreen() * t + b.getGreen() * (1 - t)),
                Math.round(a.getBlue() * t + b.getBlue() * (1 - t)));
    }

    public static Color alpha(Color c, int a) {
        return new Color(c.getRed(), c.getGreen(), c.getBlue(), a);
    }

    /* ================================================================== */
    /* Polices                                                             */
    /* ================================================================== */

    private static String family;

    /** Police d'interface : Segoe UI (Windows), police système (macOS), Inter / Noto Sans… (Linux). */
    public static synchronized String family() {
        if (family != null) return family;
        Set<String> have = new HashSet<>();
        try {
            have.addAll(Arrays.asList(GraphicsEnvironment.getLocalGraphicsEnvironment().getAvailableFontFamilyNames(Locale.ROOT)));
        } catch (Throwable ignored) {
            // pas de polices : SansSerif
        }
        String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
        String[] wanted;
        if (os.contains("win")) wanted = new String[] { "Segoe UI", "Tahoma" };
        else if (os.contains("mac")) wanted = new String[] { ".AppleSystemUIFont", "SF Pro Text", "Helvetica Neue", "Lucida Grande" };
        else wanted = new String[] { "Inter", "Inter Variable", "Noto Sans", "Cantarell", "Ubuntu", "DejaVu Sans", "Liberation Sans" };
        family = Font.SANS_SERIF;
        for (String w : wanted) {
            if (have.contains(w)) {
                family = w;
                break;
            }
        }
        return family;
    }

    /**
     * Police avec repli automatique (StyleContext renvoie une police composite) : les noms de
     * fichiers en écritures non latines restent lisibles même avec une police physique.
     */
    public static Font font(int style, float size) {
        Font f = StyleContext.getDefaultStyleContext().getFont(family(), style, Math.round(size));
        return f.getSize2D() == size ? f : f.deriveFont(size);
    }

    static final float BASE = 13f;

    /* ================================================================== */
    /* Installation                                                        */
    /* ================================================================== */

    /** Installe Metal + le thème sombre. À appeler sur l'EDT avant de créer les composants. */
    public static void install() {
        try {
            UIManager.put("swing.boldMetal", Boolean.FALSE);
            MetalLookAndFeel.setCurrentTheme(new DarkMetalTheme());
            UIManager.setLookAndFeel(new MetalLookAndFeel());
        } catch (Exception ignored) {
            // apparence par défaut : l'application reste utilisable
        }
        JFrame.setDefaultLookAndFeelDecorated(false);
        JDialog.setDefaultLookAndFeelDecorated(false);
        ToolTipManager.sharedInstance().setInitialDelay(450);
    }

    /** Thème Metal sombre : couleurs de base, polices, puis toutes les clés UIManager. */
    static final class DarkMetalTheme extends DefaultMetalTheme {
        private static ColorUIResource r(Color c) {
            return new ColorUIResource(c);
        }

        private final FontUIResource regular = new FontUIResource(font(Font.PLAIN, BASE));
        private final FontUIResource small = new FontUIResource(font(Font.PLAIN, 12f));
        private final FontUIResource title = new FontUIResource(font(Font.BOLD, BASE));

        @Override
        public String getName() {
            return "PrivaNAS";
        }

        @Override
        protected ColorUIResource getPrimary1() {
            return r(ACCENT);
        }

        @Override
        protected ColorUIResource getPrimary2() {
            return r(ACCENT_HOVER);
        }

        @Override
        protected ColorUIResource getPrimary3() {
            return r(SELECTION_ON_2);
        }

        @Override
        protected ColorUIResource getSecondary1() {
            return r(LINE_STRONG);
        }

        @Override
        protected ColorUIResource getSecondary2() {
            return r(LINE);
        }

        @Override
        protected ColorUIResource getSecondary3() {
            return r(SURFACE);
        }

        @Override
        protected ColorUIResource getBlack() {
            return r(INK);
        }

        @Override
        protected ColorUIResource getWhite() {
            return r(SURFACE_2);
        }

        @Override
        public ColorUIResource getControlTextColor() {
            return r(INK);
        }

        @Override
        public ColorUIResource getSystemTextColor() {
            return r(INK);
        }

        @Override
        public ColorUIResource getUserTextColor() {
            return r(INK);
        }

        @Override
        public ColorUIResource getInactiveControlTextColor() {
            return r(INK_FAINT);
        }

        @Override
        public ColorUIResource getInactiveSystemTextColor() {
            return r(INK_FAINT);
        }

        @Override
        public ColorUIResource getHighlightedTextColor() {
            return r(INK);
        }

        @Override
        public ColorUIResource getTextHighlightColor() {
            return r(TEXT_SELECTION);
        }

        @Override
        public ColorUIResource getFocusColor() {
            return r(ACCENT);
        }

        @Override
        public ColorUIResource getMenuBackground() {
            return r(SURFACE_2);
        }

        @Override
        public ColorUIResource getMenuForeground() {
            return r(INK);
        }

        @Override
        public ColorUIResource getMenuSelectedBackground() {
            return r(SELECTION_ON_2);
        }

        @Override
        public ColorUIResource getMenuSelectedForeground() {
            return r(INK);
        }

        @Override
        public ColorUIResource getMenuDisabledForeground() {
            return r(INK_FAINT);
        }

        @Override
        public ColorUIResource getAcceleratorForeground() {
            return r(INK_FAINT);
        }

        @Override
        public ColorUIResource getAcceleratorSelectedForeground() {
            return r(INK_SOFT);
        }

        @Override
        public ColorUIResource getSeparatorForeground() {
            return r(LINE);
        }

        @Override
        public ColorUIResource getSeparatorBackground() {
            return r(SURFACE);
        }

        @Override
        public FontUIResource getControlTextFont() {
            return regular;
        }

        @Override
        public FontUIResource getSystemTextFont() {
            return regular;
        }

        @Override
        public FontUIResource getUserTextFont() {
            return regular;
        }

        @Override
        public FontUIResource getMenuTextFont() {
            return regular;
        }

        @Override
        public FontUIResource getWindowTitleFont() {
            return title;
        }

        @Override
        public FontUIResource getSubTextFont() {
            return small;
        }

        @Override
        public void addCustomEntriesToTable(UIDefaults t) {
            super.addCustomEntriesToTable(t);
            // Classe des UI maison (préchargées : aucun souci de chargeur de classes).
            Class<?>[][] uis = { { FlatButtonUI.class }, { FlatToggleButtonUI.class }, { FlatTextFieldUI.class }, { FlatPasswordFieldUI.class },
                    { FlatComboBoxUI.class }, { FlatScrollBarUI.class }, { FlatProgressBarUI.class }, { FlatSeparatorUI.class } };
            String[] ids = { "ButtonUI", "ToggleButtonUI", "TextFieldUI", "PasswordFieldUI", "ComboBoxUI", "ScrollBarUI", "ProgressBarUI", "SeparatorUI" };
            for (int i = 0; i < ids.length; i++) {
                t.put(ids[i], uis[i][0].getName());
                t.put(uis[i][0].getName(), uis[i][0]);
            }
            t.put("PopupMenuSeparatorUI", FlatSeparatorUI.class.getName());
            t.put("MenuBarUI", "javax.swing.plaf.basic.BasicMenuBarUI");
            t.put("ScrollPaneUI", "javax.swing.plaf.basic.BasicScrollPaneUI");

            ColorUIResource bg = r(BG), s1 = r(SURFACE), s2 = r(SURFACE_2), s3 = r(SURFACE_3), ink = r(INK), soft = r(INK_SOFT), faint = r(INK_FAINT),
                    line = r(LINE), sel = r(SELECTION), selMenu = r(SELECTION_ON_2), textSel = r(TEXT_SELECTION), accent = r(ACCENT);
            Border none = new BorderUIResource(new EmptyBorder(0, 0, 0, 0));
            Border cell = new BorderUIResource(new EmptyBorder(1, 6, 1, 6));
            Border lineBorder = new BorderUIResource(new LineBorder(LINE));
            Border popup = new BorderUIResource(new CompoundBorder(new LineBorder(LINE_STRONG), new EmptyBorder(5, 0, 5, 0)));
            Border field = new FieldBorder();
            FontUIResource small12 = new FontUIResource(font(Font.PLAIN, 12f));

            Object[] kv = {
                    // Fenêtres, panneaux, libellés
                    "control", s1, "window", s1, "Panel.background", s1, "Panel.foreground", ink, "Viewport.background", bg, "Viewport.foreground", ink,
                    "Label.foreground", ink, "Label.disabledForeground", faint, "TitledBorder.titleColor", soft,
                    "TitledBorder.border", lineBorder, "RootPane.background", s1, "Separator.foreground", line, "Separator.background", s1,
                    "Separator.shadow", line, "Separator.highlight", s1,

                    // Boutons
                    "Button.background", s2, "Button.foreground", ink, "Button.disabledText", faint, "Button.select", s3, "Button.focus", accent,
                    "Button.border", new BorderUIResource(new EmptyBorder(7, 14, 7, 14)), "Button.margin", new InsetsUIResource(0, 0, 0, 0),
                    "Button.rollover", Boolean.TRUE, "Button.iconTextGap", 7,
                    "ToggleButton.background", s2, "ToggleButton.foreground", ink, "ToggleButton.select", s3, "ToggleButton.disabledText", faint,
                    "ToggleButton.border", new BorderUIResource(new EmptyBorder(6, 8, 6, 8)), "ToggleButton.margin", new InsetsUIResource(0, 0, 0, 0),
                    "CheckBox.background", s1, "CheckBox.foreground", ink, "CheckBox.focus", accent, "CheckBox.disabledText", faint,
                    "RadioButton.background", s1, "RadioButton.foreground", ink, "RadioButton.focus", accent, "RadioButton.disabledText", faint,

                    // Champs de saisie
                    "TextField.background", s2, "TextField.foreground", ink, "TextField.caretForeground", ink, "TextField.selectionBackground", textSel,
                    "TextField.selectionForeground", ink, "TextField.inactiveForeground", faint, "TextField.inactiveBackground", s1, "TextField.border", field,
                    "TextField.margin", new InsetsUIResource(0, 0, 0, 0), "TextField.disabledBackground", s1,
                    "PasswordField.background", s2, "PasswordField.foreground", ink, "PasswordField.caretForeground", ink,
                    "PasswordField.selectionBackground", textSel, "PasswordField.selectionForeground", ink, "PasswordField.inactiveForeground", faint,
                    "PasswordField.inactiveBackground", s1, "PasswordField.border", field, "PasswordField.echoChar", '•',
                    "PasswordField.margin", new InsetsUIResource(0, 0, 0, 0),
                    "FormattedTextField.background", s2, "FormattedTextField.foreground", ink, "FormattedTextField.caretForeground", ink,
                    "FormattedTextField.selectionBackground", textSel, "FormattedTextField.selectionForeground", ink, "FormattedTextField.border", field,
                    "FormattedTextField.inactiveForeground", faint, "FormattedTextField.inactiveBackground", s1,
                    "TextArea.background", s2, "TextArea.foreground", ink, "TextArea.caretForeground", ink, "TextArea.selectionBackground", textSel,
                    "TextArea.selectionForeground", ink, "TextArea.inactiveForeground", faint,
                    "EditorPane.background", s2, "EditorPane.foreground", ink, "EditorPane.caretForeground", ink, "EditorPane.selectionBackground", textSel,
                    "TextPane.background", s2, "TextPane.foreground", ink, "TextPane.caretForeground", ink, "TextPane.selectionBackground", textSel,

                    // Listes déroulantes
                    "ComboBox.background", s2, "ComboBox.foreground", ink, "ComboBox.selectionBackground", selMenu, "ComboBox.selectionForeground", ink,
                    "ComboBox.disabledBackground", s1, "ComboBox.disabledForeground", faint, "ComboBox.buttonBackground", s2,
                    "ComboBox.border", field, "ComboBox.padding", new InsetsUIResource(0, 0, 0, 0), "ComboPopup.border", popup,

                    // Listes, tableaux, arbres
                    "List.background", bg, "List.foreground", ink, "List.selectionBackground", sel, "List.selectionForeground", ink,
                    "List.focusCellHighlightBorder", cell, "List.cellNoFocusBorder", cell, "List.dropLineColor", accent,
                    "Table.background", s1, "Table.foreground", ink, "Table.selectionBackground", sel, "Table.selectionForeground", ink,
                    "Table.gridColor", line, "Table.focusCellHighlightBorder", cell, "Table.cellNoFocusBorder", cell, "Table.dropLineColor", accent,
                    "Table.dropLineShortColor", accent, "Table.scrollPaneBorder", none,
                    "Table.ascendingSortIcon", new Glyph(Glyph.CHEVRON_UP, 10, INK_SOFT), "Table.descendingSortIcon", new Glyph(Glyph.CHEVRON_DOWN, 10, INK_SOFT),
                    "TableHeader.background", s1, "TableHeader.foreground", soft, "TableHeader.font", small12,
                    "TableHeader.cellBorder", new BorderUIResource(new CompoundBorder(new MatteBorder(0, 0, 1, 0, LINE), new EmptyBorder(7, 10, 7, 10))),
                    "Tree.background", bg, "Tree.foreground", ink, "Tree.textBackground", bg, "Tree.textForeground", ink,
                    "Tree.selectionBackground", sel, "Tree.selectionForeground", ink, "Tree.selectionBorderColor", accent, "Tree.hash", line,

                    // Défilement
                    "ScrollPane.background", s1, "ScrollPane.foreground", ink, "ScrollPane.border", lineBorder, "ScrollPane.viewportBorder", null,
                    "ScrollBar.width", 10, "ScrollBar.background", s1, "ScrollBar.track", s1, "ScrollBar.thumb", r(LINE_STRONG),
                    "ScrollBar.thumbHighlight", r(LINE_STRONG), "ScrollBar.thumbShadow", r(LINE_STRONG), "ScrollBar.thumbDarkShadow", r(LINE_STRONG),

                    // Menus et menus contextuels
                    "MenuBar.background", s1, "MenuBar.foreground", ink, "MenuBar.borderColor", line,
                    "MenuBar.border", new BorderUIResource(new CompoundBorder(new MatteBorder(0, 0, 1, 0, LINE), new EmptyBorder(2, 6, 2, 6))),
                    "Menu.background", s1, "Menu.foreground", ink, "Menu.selectionBackground", s3, "Menu.selectionForeground", ink,
                    "Menu.disabledForeground", faint, "Menu.acceleratorForeground", faint, "Menu.acceleratorSelectionForeground", soft,
                    "Menu.border", new BorderUIResource(new EmptyBorder(5, 10, 5, 10)), "Menu.borderPainted", Boolean.FALSE, "Menu.opaque", Boolean.FALSE,
                    "MenuItem.background", s2, "MenuItem.foreground", ink, "MenuItem.selectionBackground", selMenu, "MenuItem.selectionForeground", ink,
                    "MenuItem.disabledForeground", faint, "MenuItem.acceleratorForeground", faint, "MenuItem.acceleratorSelectionForeground", soft,
                    "MenuItem.border", new BorderUIResource(new EmptyBorder(6, 12, 6, 18)), "MenuItem.borderPainted", Boolean.FALSE,
                    "CheckBoxMenuItem.background", s2, "CheckBoxMenuItem.foreground", ink, "CheckBoxMenuItem.selectionBackground", selMenu,
                    "CheckBoxMenuItem.selectionForeground", ink, "CheckBoxMenuItem.border", new BorderUIResource(new EmptyBorder(6, 12, 6, 18)),
                    "RadioButtonMenuItem.background", s2, "RadioButtonMenuItem.foreground", ink, "RadioButtonMenuItem.selectionBackground", selMenu,
                    "RadioButtonMenuItem.selectionForeground", ink, "RadioButtonMenuItem.border", new BorderUIResource(new EmptyBorder(6, 12, 6, 18)),
                    "PopupMenu.background", s2, "PopupMenu.foreground", ink, "PopupMenu.border", popup,
                    "PopupMenuSeparator.foreground", line, "PopupMenuSeparator.background", s2,

                    // Infobulles
                    "ToolTip.background", s3, "ToolTip.foreground", ink, "ToolTip.backgroundInactive", s3, "ToolTip.foregroundInactive", soft,
                    "ToolTip.border", new BorderUIResource(new CompoundBorder(new LineBorder(LINE_STRONG), new EmptyBorder(5, 9, 5, 9))),
                    "ToolTip.borderInactive", new BorderUIResource(new CompoundBorder(new LineBorder(LINE_STRONG), new EmptyBorder(5, 9, 5, 9))),
                    "ToolTip.hideAccelerator", Boolean.TRUE, "ToolTip.font", small12,

                    // Barres de progression
                    "ProgressBar.background", s3, "ProgressBar.foreground", accent, "ProgressBar.selectionBackground", ink,
                    "ProgressBar.selectionForeground", ink, "ProgressBar.border", none, "ProgressBar.cycleTime", 1600, "ProgressBar.repaintInterval", 40,

                    // Dialogues
                    "OptionPane.background", s1, "OptionPane.foreground", ink, "OptionPane.messageForeground", ink,
                    "OptionPane.border", new BorderUIResource(new EmptyBorder(18, 20, 14, 20)),
                    "OptionPane.messageAreaBorder", none, "OptionPane.buttonAreaBorder", new BorderUIResource(new EmptyBorder(16, 0, 0, 0)),
                    "OptionPane.errorIcon", new DialogIcon(DANGER, "!"), "OptionPane.warningIcon", new DialogIcon(WARN, "!"),
                    "OptionPane.informationIcon", new DialogIcon(ACCENT, "i"), "OptionPane.questionIcon", new DialogIcon(ACCENT, "?"),

                    // Sélecteur de fichiers
                    "FileChooser.listViewBackground", bg, "FileChooser.listViewBorder", lineBorder,
                    "FileView.directoryIcon", new Glyph(Glyph.FOLDER, 16), "FileView.fileIcon", new Glyph(Glyph.FILE, 16),
                    "FileView.computerIcon", new Glyph(Glyph.COMPUTER, 16), "FileView.hardDriveIcon", new Glyph(Glyph.DRIVE, 16),
                    "FileView.floppyDriveIcon", new Glyph(Glyph.DRIVE, 16),
                    "FileChooser.upFolderIcon", new Glyph(Glyph.UP, 16), "FileChooser.homeFolderIcon", new Glyph(Glyph.HOME, 16),
                    "FileChooser.newFolderIcon", new Glyph(Glyph.FOLDER_PLUS, 16), "FileChooser.listViewIcon", new Glyph(Glyph.LIST, 16),
                    "FileChooser.detailsViewIcon", new Glyph(Glyph.DETAILS, 16),
            };
            t.putDefaults(kv);
        }
    }

    /* ================================================================== */
    /* Outils de dessin                                                    */
    /* ================================================================== */

    static Graphics2D smooth(Graphics g) {
        Graphics2D g2 = (Graphics2D) g.create();
        g2.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
        g2.setRenderingHint(RenderingHints.KEY_STROKE_CONTROL, RenderingHints.VALUE_STROKE_PURE);
        return g2;
    }

    /** Couleur du premier parent opaque (pour « effacer » les coins arrondis). */
    static Color parentBackground(Component c) {
        for (Container p = c.getParent(); p != null; p = p.getParent()) {
            if (p.isOpaque()) return p.getBackground();
            if (p instanceof Card) return ((Card) p).fill;
        }
        return BG;
    }

    static int radius(JComponent c, int def) {
        Object o = c.getClientProperty(RADIUS);
        return o instanceof Integer ? (Integer) o : def;
    }

    /* ================================================================== */
    /* Boutons                                                             */
    /* ================================================================== */

    static String variant(AbstractButton b) {
        Object v = b.getClientProperty(VARIANT);
        if (v instanceof String) return (String) v;
        if (b instanceof JButton && ((JButton) b).isDefaultButton()) return PRIMARY;
        return SECONDARY;
    }

    /** Couleur du texte et des icônes d'un bouton selon sa variante et son état. */
    static Color buttonForeground(AbstractButton b) {
        boolean hover = b.getModel().isRollover() && b.isEnabled();
        switch (variant(b)) {
            case PRIMARY:
                return ACCENT_INK;
            case DANGER_BTN:
                return hover ? new Color(0xFF7A88) : DANGER;
            case GHOST:
                return hover || b.isSelected() ? INK : INK_SOFT;
            default:
                return INK;
        }
    }

    /** Couleur pour une icône dessinée, en fonction du composant qui la porte. */
    static Color foregroundFor(Component c) {
        if (c instanceof AbstractButton && (((AbstractButton) c).getUI() instanceof FlatButtonUI || ((AbstractButton) c).getUI() instanceof FlatToggleButtonUI)) {
            return buttonForeground((AbstractButton) c);
        }
        if (c == null) return INK_SOFT;
        if (!c.isEnabled()) return INK_FAINT;
        return c.getForeground();
    }

    static void paintButtonSurface(Graphics2D g, AbstractButton b) {
        ButtonModel m = b.getModel();
        boolean hover = m.isRollover() && b.isEnabled();
        boolean pressed = m.isArmed() && m.isPressed();
        boolean selected = b instanceof JToggleButton && m.isSelected();
        Color fill;
        Color line;
        switch (variant(b)) {
            case PRIMARY:
                fill = pressed ? blend(ACCENT, BG, 0.82f) : hover ? ACCENT_HOVER : ACCENT;
                line = null;
                break;
            case DANGER_BTN:
                fill = pressed ? alpha(DANGER, 64) : hover ? alpha(DANGER, 42) : DANGER_SOFT;
                line = hover ? alpha(DANGER, 150) : DANGER_LINE;
                break;
            case GHOST:
                fill = pressed || selected ? SURFACE_3 : hover ? SURFACE_2 : null;
                line = hover || selected ? LINE : null;
                break;
            default:
                fill = pressed || selected ? blend(SURFACE_3, LINE_STRONG, 0.5f) : hover ? SURFACE_3 : SURFACE_2;
                line = hover ? LINE_HOVER : LINE_STRONG;
        }
        float w = b.getWidth(), h = b.getHeight();
        float arc = radius(b, 7) * 2f;
        if (fill != null && b.isContentAreaFilled()) {
            g.setColor(fill);
            g.fill(new RoundRectangle2D.Float(0, 0, w, h, arc, arc));
            if (PRIMARY.equals(variant(b))) {
                // léger reflet en haut, comme le inset box-shadow du web
                g.setColor(new Color(255, 255, 255, 40));
                g.draw(new Line2D.Float(arc / 2, 0.5f, w - arc / 2, 0.5f));
            }
        }
        if (line != null && b.isBorderPainted()) {
            g.setColor(line);
            g.draw(new RoundRectangle2D.Float(0.5f, 0.5f, w - 1, h - 1, arc, arc));
        }
    }

    static void paintButtonText(Graphics g, AbstractButton b, Rectangle r, String text, int shift) {
        FontMetrics fm = b.getFontMetrics(b.getFont());
        g.setColor(buttonForeground(b));
        g.setFont(b.getFont());
        BasicGraphicsUtils.drawStringUnderlineCharAt(b, (Graphics2D) g, text, b.getDisplayedMnemonicIndex(), r.x + shift, r.y + fm.getAscent() + shift);
    }

    static void paintButtonFocus(Graphics g, AbstractButton b) {
        if (!b.isFocusPainted() || !b.hasFocus() || !b.isBorderPainted() && !b.isContentAreaFilled()) return;
        Graphics2D g2 = smooth(g);
        float arc = radius(b, 7) * 2f;
        g2.setColor(PRIMARY.equals(variant(b)) ? new Color(255, 255, 255, 120) : ACCENT_LINE);
        g2.setStroke(new BasicStroke(1.5f));
        g2.draw(new RoundRectangle2D.Float(1.5f, 1.5f, b.getWidth() - 3, b.getHeight() - 3, arc - 2, arc - 2));
        g2.dispose();
    }

    /** Bouton peint à la main : fond arrondi, variantes et états survol / appuyé / désactivé. */
    public static class FlatButtonUI extends BasicButtonUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatButtonUI();
        }

        @Override
        protected void installDefaults(AbstractButton b) {
            super.installDefaults(b);
            b.setOpaque(false);
            b.setRolloverEnabled(true);
        }

        @Override
        public void update(Graphics g, JComponent c) {
            paint(g, c);
        }

        @Override
        public void paint(Graphics g, JComponent c) {
            AbstractButton b = (AbstractButton) c;
            Graphics2D g2 = smooth(g);
            try {
                if (!b.isEnabled()) g2.setComposite(AlphaComposite.SrcOver.derive(0.42f));
                paintButtonSurface(g2, b);
                super.paint(g2, c);
            } finally {
                g2.dispose();
            }
        }

        @Override
        protected void paintText(Graphics g, AbstractButton b, Rectangle r, String text) {
            paintButtonText(g, b, r, text, getTextShiftOffset());
        }

        @Override
        protected void paintFocus(Graphics g, AbstractButton b, Rectangle viewRect, Rectangle textRect, Rectangle iconRect) {
            paintButtonFocus(g, b);
        }

        @Override
        protected void paintButtonPressed(Graphics g, AbstractButton b) {
            // l'état appuyé est déjà dans le fond
        }
    }

    /** Bouton à bascule (vues liste / détails du sélecteur de fichiers). */
    public static class FlatToggleButtonUI extends BasicToggleButtonUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatToggleButtonUI();
        }

        @Override
        protected void installDefaults(AbstractButton b) {
            super.installDefaults(b);
            b.setOpaque(false);
            b.setRolloverEnabled(true);
            if (b.getClientProperty(VARIANT) == null) b.putClientProperty(VARIANT, GHOST);
        }

        @Override
        public void update(Graphics g, JComponent c) {
            paint(g, c);
        }

        @Override
        public void paint(Graphics g, JComponent c) {
            AbstractButton b = (AbstractButton) c;
            Graphics2D g2 = smooth(g);
            try {
                if (!b.isEnabled()) g2.setComposite(AlphaComposite.SrcOver.derive(0.42f));
                paintButtonSurface(g2, b);
                super.paint(g2, c);
            } finally {
                g2.dispose();
            }
        }

        @Override
        protected void paintText(Graphics g, AbstractButton b, Rectangle r, String text) {
            paintButtonText(g, b, r, text, getTextShiftOffset());
        }

        @Override
        protected void paintFocus(Graphics g, AbstractButton b, Rectangle viewRect, Rectangle textRect, Rectangle iconRect) {
            paintButtonFocus(g, b);
        }

        @Override
        protected void paintButtonPressed(Graphics g, AbstractButton b) {
            // dans le fond
        }
    }

    /** Fabrique : bouton arrondi d'une variante donnée (PRIMARY, SECONDARY, GHOST, DANGER_BTN). */
    public static JButton button(String text, Icon icon, String variant) {
        JButton b = new JButton(text, icon);
        return style(b, variant);
    }

    public static JButton button(Action a, String variant) {
        return style(new JButton(a), variant);
    }

    static JButton style(JButton b, String variant) {
        b.putClientProperty(VARIANT, variant);
        b.setCursor(Cursor.getPredefinedCursor(Cursor.HAND_CURSOR));
        b.setIconTextGap(7);
        b.setFont(font(PRIMARY.equals(variant) ? Font.BOLD : Font.PLAIN, BASE));
        return b;
    }

    /** Gros bouton (connexion). */
    public static JButton large(JButton b) {
        b.setBorder(new EmptyBorder(11, 20, 11, 20));
        b.setFont(font(Font.BOLD, 14f));
        b.putClientProperty(RADIUS, 9);
        return b;
    }

    /** Petit bouton (actions secondaires d'un en-tête). */
    public static JButton small(JButton b) {
        b.setBorder(new EmptyBorder(5, 10, 5, 10));
        b.setFont(font(Font.PLAIN, 12f));
        b.setIconTextGap(6);
        return b;
    }

    /** Bouton icône seule (le texte de l'action reste dans l'infobulle et les menus). */
    public static JButton iconOnly(JButton b) {
        b.setHideActionText(true);
        b.setText(null);
        b.setBorder(new EmptyBorder(8, 9, 8, 9));
        return b;
    }

    /* ================================================================== */
    /* Champs de saisie                                                    */
    /* ================================================================== */

    /** Bordure arrondie des champs : line-strong, survol plus clair, accent au focus. */
    public static final class FieldBorder extends AbstractBorder implements UIResource {
        private static final long serialVersionUID = 1L;

        @Override
        public void paintBorder(Component c, Graphics g, int x, int y, int w, int h) {
            Graphics2D g2 = smooth(g);
            float arc = (c instanceof JComponent ? radius((JComponent) c, 7) : 7) * 2f;
            boolean focus = c.isEnabled() && (c.hasFocus() || c instanceof JComboBox && ((JComboBox<?>) c).isPopupVisible());
            if (focus) {
                g2.setColor(ACCENT);
                g2.draw(new RoundRectangle2D.Float(x + 0.5f, y + 0.5f, w - 1, h - 1, arc, arc));
                g2.setColor(alpha(ACCENT, 50));
                g2.draw(new RoundRectangle2D.Float(x + 1.5f, y + 1.5f, w - 3, h - 3, arc - 2, arc - 2));
            } else {
                g2.setColor(c.isEnabled() ? LINE_STRONG : LINE);
                g2.draw(new RoundRectangle2D.Float(x + 0.5f, y + 0.5f, w - 1, h - 1, arc, arc));
            }
            g2.dispose();
        }

        @Override
        public Insets getBorderInsets(Component c, Insets i) {
            i.set(9, 12, 9, 12);
            return i;
        }
    }

    static void paintFieldBackground(Graphics g, JComponent c, Color fill) {
        Graphics2D g2 = smooth(g);
        g2.setColor(parentBackground(c));
        g2.fillRect(0, 0, c.getWidth(), c.getHeight());
        float arc = radius(c, 7) * 2f;
        g2.setColor(fill);
        g2.fill(new RoundRectangle2D.Float(0, 0, c.getWidth(), c.getHeight(), arc, arc));
        g2.dispose();
    }

    static void paintTextBackground(Graphics g, JTextComponent c) {
        if (!(c.getBorder() instanceof FieldBorder)) {
            g.setColor(c.getBackground());
            g.fillRect(0, 0, c.getWidth(), c.getHeight());
            return;
        }
        Color fill = c.getBackground();
        if (!c.isEnabled() || !c.isEditable()) fill = fill instanceof UIResource ? SURFACE : fill;
        paintFieldBackground(g, c, fill);
    }

    static void paintPlaceholder(Graphics g, JTextComponent c) {
        Object p = c.getClientProperty(PLACEHOLDER);
        if (!(p instanceof String) || c.getDocument().getLength() > 0) return;
        Graphics2D g2 = (Graphics2D) g.create();
        g2.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
        Insets in = c.getInsets();
        FontMetrics fm = c.getFontMetrics(c.getFont());
        g2.setColor(INK_FAINT);
        g2.setFont(c.getFont());
        int y = in.top + (c.getHeight() - in.top - in.bottom - fm.getHeight()) / 2 + fm.getAscent();
        g2.drawString((String) p, in.left, y);
        g2.dispose();
    }

    static final FocusListener REPAINT_ON_FOCUS = new FocusListener() {
        @Override
        public void focusGained(FocusEvent e) {
            e.getComponent().repaint();
        }

        @Override
        public void focusLost(FocusEvent e) {
            e.getComponent().repaint();
        }
    };

    /** Champ de texte arrondi (fond surface-2, bordure line-strong, focus accent, texte d'exemple). */
    public static class FlatTextFieldUI extends BasicTextFieldUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatTextFieldUI();
        }

        @Override
        protected void installListeners() {
            super.installListeners();
            getComponent().addFocusListener(REPAINT_ON_FOCUS);
        }

        @Override
        protected void uninstallListeners() {
            super.uninstallListeners();
            getComponent().removeFocusListener(REPAINT_ON_FOCUS);
        }

        @Override
        protected void paintBackground(Graphics g) {
            paintTextBackground(g, getComponent());
        }

        @Override
        protected void paintSafely(Graphics g) {
            super.paintSafely(g);
            paintPlaceholder(g, getComponent());
        }
    }

    /** Champ mot de passe, même rendu. */
    public static class FlatPasswordFieldUI extends BasicPasswordFieldUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatPasswordFieldUI();
        }

        @Override
        protected void installListeners() {
            super.installListeners();
            getComponent().addFocusListener(REPAINT_ON_FOCUS);
        }

        @Override
        protected void uninstallListeners() {
            super.uninstallListeners();
            getComponent().removeFocusListener(REPAINT_ON_FOCUS);
        }

        @Override
        protected void paintBackground(Graphics g) {
            paintTextBackground(g, getComponent());
        }

        @Override
        protected void paintSafely(Graphics g) {
            super.paintSafely(g);
            paintPlaceholder(g, getComponent());
        }
    }

    /** Liste déroulante arrondie avec chevron dessiné. */
    public static class FlatComboBoxUI extends BasicComboBoxUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatComboBoxUI();
        }

        @Override
        protected void installListeners() {
            super.installListeners();
            comboBox.addFocusListener(REPAINT_ON_FOCUS);
        }

        @Override
        protected void uninstallListeners() {
            super.uninstallListeners();
            comboBox.removeFocusListener(REPAINT_ON_FOCUS);
        }

        @Override
        protected JButton createArrowButton() {
            JButton b = new JButton(new Glyph(Glyph.CHEVRON_DOWN, 12, INK_SOFT));
            b.setContentAreaFilled(false);
            b.setBorderPainted(false);
            b.setFocusable(false);
            b.setBorder(new EmptyBorder(0, 2, 0, 6));
            b.setName("ComboBox.arrowButton");
            return b;
        }

        @Override
        public void update(Graphics g, JComponent c) {
            if (c.getBorder() instanceof FieldBorder) {
                paintFieldBackground(g, c, c.isEnabled() ? c.getBackground() : SURFACE);
            } else if (c.isOpaque()) {
                g.setColor(c.getBackground());
                g.fillRect(0, 0, c.getWidth(), c.getHeight());
            }
            paint(g, c);
        }

        @Override
        public void paintCurrentValueBackground(Graphics g, Rectangle bounds, boolean hasFocus) {
            // fond déjà peint (arrondi)
        }

        @Override
        public void paintCurrentValue(Graphics g, Rectangle bounds, boolean hasFocus) {
            ListCellRenderer<? super Object> r = comboBox.getRenderer();
            Component c = r.getListCellRendererComponent(listBox, comboBox.getSelectedItem(), -1, false, false);
            c.setFont(comboBox.getFont());
            c.setForeground(comboBox.isEnabled() ? comboBox.getForeground() : INK_FAINT);
            c.setBackground(comboBox.getBackground());
            boolean wasOpaque = c instanceof JComponent && c.isOpaque();
            if (c instanceof JComponent) ((JComponent) c).setOpaque(false);
            currentValuePane.paintComponent(g, c, comboBox, bounds.x, bounds.y, bounds.width, bounds.height, c instanceof JPanel);
            if (c instanceof JComponent) ((JComponent) c).setOpaque(wasOpaque);
        }
    }

    /* ================================================================== */
    /* Barres de défilement, progression, séparateurs                      */
    /* ================================================================== */

    /** Barre de défilement fine et arrondie, sans flèches, piste transparente. */
    public static class FlatScrollBarUI extends BasicScrollBarUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatScrollBarUI();
        }

        @Override
        protected void installDefaults() {
            super.installDefaults();
            scrollbar.setOpaque(false);
        }

        private static JButton zero() {
            JButton b = new JButton();
            Dimension d = new Dimension(0, 0);
            b.setPreferredSize(d);
            b.setMinimumSize(d);
            b.setMaximumSize(d);
            b.setFocusable(false);
            b.setVisible(false);
            return b;
        }

        @Override
        protected JButton createDecreaseButton(int orientation) {
            return zero();
        }

        @Override
        protected JButton createIncreaseButton(int orientation) {
            return zero();
        }

        @Override
        public Dimension getPreferredSize(JComponent c) {
            return scrollbar.getOrientation() == JScrollBar.VERTICAL ? new Dimension(10, 48) : new Dimension(48, 10);
        }

        @Override
        protected Dimension getMinimumThumbSize() {
            return new Dimension(28, 28);
        }

        @Override
        protected void paintTrack(Graphics g, JComponent c, Rectangle r) {
            // piste invisible
        }

        @Override
        protected void paintThumb(Graphics g, JComponent c, Rectangle r) {
            if (r.isEmpty() || !scrollbar.isEnabled()) return;
            Graphics2D g2 = smooth(g);
            boolean v = scrollbar.getOrientation() == JScrollBar.VERTICAL;
            float x = r.x + (v ? 2.5f : 2f), y = r.y + (v ? 2f : 2.5f), w = r.width - (v ? 5f : 4f), h = r.height - (v ? 4f : 5f);
            float arc = Math.min(w, h);
            g2.setColor(isDragging ? INK_SOFT : isThumbRollover() ? INK_FAINT : LINE_STRONG);
            g2.fill(new RoundRectangle2D.Float(x, y, w, h, arc, arc));
            g2.dispose();
        }
    }

    /** Barre de progression en pilule : piste surface-3, remplissage accent (ou la couleur du composant). */
    public static class FlatProgressBarUI extends BasicProgressBarUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatProgressBarUI();
        }

        @Override
        protected void installDefaults() {
            super.installDefaults();
            progressBar.setOpaque(false);
        }

        @Override
        public Dimension getPreferredSize(JComponent c) {
            Dimension d = super.getPreferredSize(c);
            int thick = progressBar.isStringPainted() ? Math.max(18, c.getFontMetrics(c.getFont()).getHeight() + 2) : 6;
            if (progressBar.getOrientation() == JProgressBar.HORIZONTAL) d.height = thick;
            else d.width = thick;
            return d;
        }

        private RoundRectangle2D.Float track(JComponent c) {
            Insets in = progressBar.getInsets();
            float w = c.getWidth() - in.left - in.right, h = c.getHeight() - in.top - in.bottom;
            float x = in.left, y = in.top;
            if (!progressBar.isStringPainted()) {
                if (progressBar.getOrientation() == JProgressBar.HORIZONTAL && h > 6) {
                    y += (h - 6) / 2f;
                    h = 6;
                } else if (progressBar.getOrientation() == JProgressBar.VERTICAL && w > 6) {
                    x += (w - 6) / 2f;
                    w = 6;
                }
            }
            float arc = Math.min(w, h);
            return new RoundRectangle2D.Float(x, y, w, h, arc, arc);
        }

        @Override
        protected void paintDeterminate(Graphics g, JComponent c) {
            Graphics2D g2 = smooth(g);
            RoundRectangle2D.Float t = track(c);
            g2.setColor(SURFACE_3);
            g2.fill(t);
            Insets in = progressBar.getInsets();
            int amount = getAmountFull(in, c.getWidth() - in.left - in.right, c.getHeight() - in.top - in.bottom);
            if (amount > 0) {
                g2.clip(t);
                g2.setColor(progressBar.getForeground());
                if (progressBar.getOrientation() == JProgressBar.HORIZONTAL) {
                    float arc = t.height;
                    g2.fill(new RoundRectangle2D.Float(t.x, t.y, Math.max(arc, amount), t.height, arc, arc));
                } else {
                    float arc = t.width;
                    g2.fill(new RoundRectangle2D.Float(t.x, t.y + t.height - amount, t.width, Math.max(arc, amount), arc, arc));
                }
            }
            g2.dispose();
            paintLabel(g, c);
        }

        @Override
        protected void paintIndeterminate(Graphics g, JComponent c) {
            Graphics2D g2 = smooth(g);
            RoundRectangle2D.Float t = track(c);
            g2.setColor(SURFACE_3);
            g2.fill(t);
            Rectangle box = getBox(new Rectangle());
            if (box != null) {
                g2.clip(t);
                g2.setColor(progressBar.getForeground());
                if (progressBar.getOrientation() == JProgressBar.HORIZONTAL) {
                    g2.fill(new RoundRectangle2D.Float(box.x, t.y, box.width, t.height, t.height, t.height));
                } else {
                    g2.fill(new RoundRectangle2D.Float(t.x, box.y, t.width, box.height, t.width, t.width));
                }
            }
            g2.dispose();
            paintLabel(g, c);
        }

        private void paintLabel(Graphics g, JComponent c) {
            if (!progressBar.isStringPainted()) return;
            String s = progressBar.getString();
            if (s == null || s.isEmpty()) return;
            Graphics2D g2 = (Graphics2D) g.create();
            g2.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
            g2.setFont(c.getFont());
            FontMetrics fm = g2.getFontMetrics();
            g2.setColor(INK);
            g2.drawString(s, (c.getWidth() - fm.stringWidth(s)) / 2, (c.getHeight() - fm.getHeight()) / 2 + fm.getAscent());
            g2.dispose();
        }
    }

    /** Séparateur : une seule ligne fine (pas le double trait Metal). */
    public static class FlatSeparatorUI extends BasicSeparatorUI {
        public static ComponentUI createUI(JComponent c) {
            return new FlatSeparatorUI();
        }

        @Override
        public void paint(Graphics g, JComponent c) {
            JSeparator s = (JSeparator) c;
            g.setColor(c.getParent() instanceof JPopupMenu ? LINE_STRONG : LINE);
            if (s.getOrientation() == SwingConstants.VERTICAL) {
                g.fillRect(c.getWidth() / 2, 0, 1, c.getHeight());
            } else {
                int inset = c.getParent() instanceof JPopupMenu ? 8 : 0;
                g.fillRect(inset, c.getHeight() / 2, c.getWidth() - 2 * inset, 1);
            }
        }

        @Override
        public Dimension getPreferredSize(JComponent c) {
            return ((JSeparator) c).getOrientation() == SwingConstants.VERTICAL ? new Dimension(9, 0) : new Dimension(0, 9);
        }
    }

    /* ================================================================== */
    /* Conteneurs                                                          */
    /* ================================================================== */

    /** Panneau « carte » arrondi (fond + bordure 1 px). */
    public static class Card extends JPanel {
        private static final long serialVersionUID = 1L;
        Color fill;
        Color line;
        final int radius;

        public Card(LayoutManager lm, Color fill, Color line, int radius) {
            super(lm);
            this.fill = fill;
            this.line = line;
            this.radius = radius;
            setOpaque(false);
        }

        public void setColors(Color fill, Color line) {
            this.fill = fill;
            this.line = line;
            repaint();
        }

        @Override
        protected void paintComponent(Graphics g) {
            Graphics2D g2 = smooth(g);
            float arc = radius * 2f;
            if (fill != null) {
                g2.setColor(fill);
                g2.fill(new RoundRectangle2D.Float(0, 0, getWidth(), getHeight(), arc, arc));
            }
            if (line != null) {
                g2.setColor(line);
                g2.draw(new RoundRectangle2D.Float(0.5f, 0.5f, getWidth() - 1, getHeight() - 1, arc, arc));
            }
            g2.dispose();
        }
    }

    /** Fond de page (bg + halo accent discret en haut), qui suit la taille de la vue si elle est plus grande. */
    public static class Backdrop extends JPanel implements Scrollable {
        private static final long serialVersionUID = 1L;

        public Backdrop(LayoutManager lm) {
            super(lm);
            setBackground(BG);
            setOpaque(true);
        }

        @Override
        protected void paintComponent(Graphics g) {
            Graphics2D g2 = (Graphics2D) g.create();
            int w = getWidth(), h = getHeight();
            g2.setColor(BG);
            g2.fillRect(0, 0, w, h);
            float r = Math.max(w, h) * 0.7f;
            if (r > 0) {
                g2.setPaint(new RadialGradientPaint(new Point2D.Float(w / 2f, -h * 0.18f), r, new float[] { 0f, 1f },
                        new Color[] { new Color(76, 134, 255, 46), new Color(76, 134, 255, 0) }));
                g2.fillRect(0, 0, w, h);
            }
            g2.dispose();
        }

        @Override
        public Dimension getPreferredScrollableViewportSize() {
            return getPreferredSize();
        }

        @Override
        public int getScrollableUnitIncrement(Rectangle r, int o, int d) {
            return 16;
        }

        @Override
        public int getScrollableBlockIncrement(Rectangle r, int o, int d) {
            return 96;
        }

        @Override
        public boolean getScrollableTracksViewportWidth() {
            return getParent() instanceof JViewport && getParent().getWidth() > getPreferredSize().width;
        }

        @Override
        public boolean getScrollableTracksViewportHeight() {
            return getParent() instanceof JViewport && getParent().getHeight() > getPreferredSize().height;
        }
    }

    /** JScrollPane sans bordure, fond uni. */
    public static JScrollPane scroll(Component view, Color bg) {
        JScrollPane sp = new JScrollPane(view);
        sp.setBorder(BorderFactory.createEmptyBorder());
        sp.setViewportBorder(null);
        sp.setBackground(bg);
        sp.getViewport().setBackground(bg);
        sp.getVerticalScrollBar().setUnitIncrement(16);
        sp.getHorizontalScrollBar().setUnitIncrement(16);
        JPanel corner = new JPanel();
        corner.setBackground(bg);
        sp.setCorner(ScrollPaneConstants.UPPER_RIGHT_CORNER, corner);
        JPanel corner2 = new JPanel();
        corner2.setBackground(bg);
        sp.setCorner(ScrollPaneConstants.LOWER_RIGHT_CORNER, corner2);
        return sp;
    }

    /* ================================================================== */
    /* Libellés                                                            */
    /* ================================================================== */

    public static JLabel label(String text, Color fg, int style, float size) {
        JLabel l = new JLabel(text);
        l.setForeground(fg);
        l.setFont(font(style, size));
        return l;
    }

    /** Titre de section en petites capitales (« PARTAGES »). */
    public static JLabel section(String text) {
        JLabel l = label(text.toUpperCase(Locale.FRENCH), INK_FAINT, Font.BOLD, 11f);
        l.setBorder(new EmptyBorder(0, 10, 0, 0));
        return l;
    }

    /** Logo + « Priva » + « NAS » en accent, comme l'en-tête du web. */
    public static JComponent brand(int size) {
        JPanel p = new JPanel(new FlowLayout(FlowLayout.LEFT, 0, 0));
        p.setOpaque(false);
        JLabel logo = new JLabel(new LogoIcon(Math.round(size * 1.2f), ACCENT));
        logo.setBorder(new EmptyBorder(0, 0, 0, Math.max(8, size / 3)));
        JLabel a = label("Priva", INK, Font.BOLD, size);
        JLabel b = label("NAS", ACCENT, Font.BOLD, size);
        p.add(logo);
        p.add(a);
        p.add(b);
        return p;
    }

    /** Pastille de couleur (état). */
    public static Icon dot(Color c, int size) {
        return new Icon() {
            @Override
            public void paintIcon(Component comp, Graphics g, int x, int y) {
                Graphics2D g2 = smooth(g);
                g2.setColor(alpha(c, 60));
                g2.fill(new Ellipse2D.Float(x, y, size, size));
                g2.setColor(c);
                g2.fill(new Ellipse2D.Float(x + size * 0.2f, y + size * 0.2f, size * 0.6f, size * 0.6f));
                g2.dispose();
            }

            @Override
            public int getIconWidth() {
                return size;
            }

            @Override
            public int getIconHeight() {
                return size;
            }
        };
    }

    /* ================================================================== */
    /* Logo et icônes dessinées                                            */
    /* ================================================================== */

    /** Le « P » PrivaHost (mêmes tracés que le SVG du web, viewBox 580×808). */
    public static Shape logoShape() {
        Path2D.Float p = new Path2D.Float();
        p.moveTo(10, 110);
        p.lineTo(112, 10);
        p.lineTo(310, 10);
        p.curveTo(455, 10, 568, 125, 568, 277);
        p.curveTo(568, 420, 455, 532, 320, 532);
        p.curveTo(255, 532, 210, 565, 185, 610);
        p.lineTo(185, 497);
        p.curveTo(185, 440, 230, 392, 285, 392);
        p.curveTo(360, 392, 417, 335, 417, 265);
        p.curveTo(417, 200, 365, 146, 305, 146);
        p.lineTo(166, 146);
        p.lineTo(166, 357);
        p.lineTo(10, 510);
        p.closePath();
        p.moveTo(10, 542);
        p.lineTo(166, 395);
        p.lineTo(166, 650);
        p.lineTo(10, 798);
        p.closePath();
        return p;
    }

    /** Dessine le logo dans un rectangle de hauteur h (largeur proportionnelle). */
    public static void paintLogo(Graphics2D g, float x, float y, float h, Color c) {
        Graphics2D g2 = (Graphics2D) g.create();
        g2.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
        g2.translate(x, y);
        double s = h / 808.0;
        g2.scale(s, s);
        g2.setColor(c);
        g2.fill(logoShape());
        g2.dispose();
    }

    public static final class LogoIcon implements Icon {
        final int h;
        final Color c;

        public LogoIcon(int h, Color c) {
            this.h = h;
            this.c = c;
        }

        @Override
        public void paintIcon(Component comp, Graphics g, int x, int y) {
            paintLogo((Graphics2D) g, x, y, h, c);
        }

        @Override
        public int getIconWidth() {
            return Math.round(h * 580f / 808f);
        }

        @Override
        public int getIconHeight() {
            return h;
        }
    }

    /** Icône des dialogues : pastille colorée avec « ! », « i » ou « ? ». */
    static final class DialogIcon implements Icon, UIResource {
        final Color c;
        final String glyph;

        DialogIcon(Color c, String glyph) {
            this.c = c;
            this.glyph = glyph;
        }

        @Override
        public void paintIcon(Component comp, Graphics g, int x, int y) {
            Graphics2D g2 = smooth(g);
            g2.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
            g2.setColor(alpha(c, 38));
            g2.fill(new Ellipse2D.Float(x, y, 36, 36));
            g2.setColor(alpha(c, 110));
            g2.draw(new Ellipse2D.Float(x + 0.5f, y + 0.5f, 35, 35));
            g2.setColor(c);
            g2.setFont(font(Font.BOLD, 19f));
            FontMetrics fm = g2.getFontMetrics();
            g2.drawString(glyph, x + (36 - fm.stringWidth(glyph)) / 2f, y + (36 - fm.getHeight()) / 2f + fm.getAscent());
            g2.dispose();
        }

        @Override
        public int getIconWidth() {
            return 36;
        }

        @Override
        public int getIconHeight() {
            return 36;
        }
    }

    /**
     * Icônes vectorielles dessinées en Java2D (grille 16×16, traits arrondis), aux couleurs du
     * thème. Sans couleur imposée, elles prennent celle du texte du composant qui les porte.
     */
    public static final class Glyph implements Icon, UIResource {
        public static final int BACK = 0, REFRESH = 1, HOME = 2, FOLDER_PLUS = 3, UPLOAD = 4, DOWNLOAD = 5, OPEN = 6, RENAME = 7, TRASH = 8,
                DRIVE = 9, GLOBE = 10, LOGOUT = 11, SERVER = 12, CHEVRON_DOWN = 13, CHEVRON_UP = 14, CHEVRON_RIGHT = 15, FOLDER = 16, FILE = 17,
                SHARE = 18, PLUS = 19, LIST = 20, DETAILS = 21, UP = 22, COMPUTER = 23, CHECK = 24, CROSS = 25, SEARCH = 26;

        final int kind;
        final int size;
        final Color color;

        public Glyph(int kind, int size) {
            this(kind, size, null);
        }

        public Glyph(int kind, int size, Color color) {
            this.kind = kind;
            this.size = size;
            this.color = color;
        }

        @Override
        public int getIconWidth() {
            return size;
        }

        @Override
        public int getIconHeight() {
            return size;
        }

        private static Path2D poly(double... xy) {
            Path2D.Double p = new Path2D.Double();
            p.moveTo(xy[0], xy[1]);
            for (int i = 2; i < xy.length; i += 2) p.lineTo(xy[i], xy[i + 1]);
            return p;
        }

        private static Shape closed(double... xy) {
            Path2D p = poly(xy);
            p.closePath();
            return p;
        }

        @Override
        public void paintIcon(Component c, Graphics g, int x, int y) {
            Graphics2D g2 = smooth(g);
            g2.translate(x, y);
            g2.scale(size / 16.0, size / 16.0);
            Color fg = kind == FILE || kind == FOLDER || kind == SHARE ? color : color != null ? color : foregroundFor(c);
            g2.setColor(fg == null ? INK_SOFT : fg);
            g2.setStroke(new BasicStroke(1.5f, BasicStroke.CAP_ROUND, BasicStroke.JOIN_ROUND));
            draw(g2, fg);
            g2.dispose();
        }

        private void draw(Graphics2D g, Color fg) {
            switch (kind) {
                case BACK:
                    g.draw(poly(13, 8, 3.5, 8));
                    g.draw(poly(7.5, 3.5, 3, 8, 7.5, 12.5));
                    break;
                case REFRESH:
                    g.draw(new Arc2D.Double(2.75, 2.75, 10.5, 10.5, 30, 300, Arc2D.OPEN));
                    g.draw(poly(9.7, 11.4, 12.55, 10.6, 13.3, 13.5));
                    break;
                case HOME:
                    g.draw(poly(2, 8, 8, 2.75, 14, 8));
                    g.draw(poly(4, 6.5, 4, 13.5, 12, 13.5, 12, 6.5));
                    g.draw(poly(6.75, 13.5, 6.75, 10, 9.25, 10, 9.25, 13.5));
                    break;
                case FOLDER_PLUS:
                    g.draw(closed(1.75, 12.75, 1.75, 3.25, 6, 3.25, 7.5, 4.75, 14.25, 4.75, 14.25, 12.75));
                    g.draw(poly(8, 6.75, 8, 10.75));
                    g.draw(poly(6, 8.75, 10, 8.75));
                    break;
                case UPLOAD:
                    g.draw(poly(8, 10.5, 8, 2.5));
                    g.draw(poly(4.5, 6, 8, 2.5, 11.5, 6));
                    g.draw(poly(2.5, 10.5, 2.5, 13.5, 13.5, 13.5, 13.5, 10.5));
                    break;
                case DOWNLOAD:
                    g.draw(poly(8, 2.5, 8, 10));
                    g.draw(poly(4.5, 6.75, 8, 10.25, 11.5, 6.75));
                    g.draw(poly(2.5, 10.5, 2.5, 13.5, 13.5, 13.5, 13.5, 10.5));
                    break;
                case OPEN:
                    g.draw(poly(9, 2.5, 13.5, 2.5, 13.5, 7));
                    g.draw(poly(13.5, 2.5, 7.5, 8.5));
                    g.draw(poly(11.5, 9.5, 11.5, 13.5, 2.5, 13.5, 2.5, 4.5, 6.5, 4.5));
                    break;
                case RENAME:
                    g.draw(closed(2.75, 13.25, 3.25, 10.25, 10.75, 2.75, 13.25, 5.25, 5.75, 12.75));
                    g.draw(poly(9.25, 4.25, 11.75, 6.75));
                    break;
                case TRASH:
                    g.draw(poly(2.5, 4.5, 13.5, 4.5));
                    g.draw(poly(6, 4.5, 6, 2.5, 10, 2.5, 10, 4.5));
                    g.draw(poly(4, 4.5, 4.8, 13.5, 11.2, 13.5, 12, 4.5));
                    g.draw(poly(6.8, 7, 6.8, 11));
                    g.draw(poly(9.2, 7, 9.2, 11));
                    break;
                case DRIVE:
                    g.draw(new RoundRectangle2D.Double(1.75, 8.5, 12.5, 5, 3, 3));
                    g.draw(poly(2.25, 8.75, 4.25, 3, 11.75, 3, 13.75, 8.75));
                    g.fill(new Ellipse2D.Double(10.4, 10.2, 1.7, 1.7));
                    break;
                case GLOBE:
                    g.draw(new Ellipse2D.Double(2, 2, 12, 12));
                    g.draw(new Ellipse2D.Double(5.25, 2, 5.5, 12));
                    g.draw(poly(2, 8, 14, 8));
                    break;
                case LOGOUT:
                    g.draw(poly(7, 2.5, 3, 2.5, 3, 13.5, 7, 13.5));
                    g.draw(poly(6.5, 8, 13.5, 8));
                    g.draw(poly(10.5, 5, 13.5, 8, 10.5, 11));
                    break;
                case SERVER:
                    g.draw(new RoundRectangle2D.Double(2, 2.5, 12, 4.75, 3, 3));
                    g.draw(new RoundRectangle2D.Double(2, 8.75, 12, 4.75, 3, 3));
                    g.fill(new Ellipse2D.Double(4, 4.1, 1.6, 1.6));
                    g.fill(new Ellipse2D.Double(4, 10.35, 1.6, 1.6));
                    break;
                case CHEVRON_DOWN:
                    g.draw(poly(4, 6, 8, 10, 12, 6));
                    break;
                case CHEVRON_UP:
                    g.draw(poly(4, 10, 8, 6, 12, 10));
                    break;
                case CHEVRON_RIGHT:
                    g.draw(poly(6, 4, 10, 8, 6, 12));
                    break;
                case PLUS:
                    g.draw(poly(8, 3, 8, 13));
                    g.draw(poly(3, 8, 13, 8));
                    break;
                case LIST:
                    for (double yy : new double[] { 4, 8, 12 }) {
                        g.fill(new Ellipse2D.Double(2, yy - 0.9, 1.8, 1.8));
                        g.draw(poly(6, yy, 14, yy));
                    }
                    break;
                case DETAILS:
                    g.draw(new RoundRectangle2D.Double(2, 2.5, 12, 11, 3, 3));
                    g.draw(poly(2, 6.25, 14, 6.25));
                    g.draw(poly(2, 9.75, 14, 9.75));
                    g.draw(poly(6, 6.25, 6, 13.5));
                    break;
                case UP:
                    g.draw(poly(8, 13, 8, 3));
                    g.draw(poly(4, 7, 8, 3, 12, 7));
                    break;
                case COMPUTER:
                    g.draw(new RoundRectangle2D.Double(1.75, 2.5, 12.5, 8.5, 3, 3));
                    g.draw(poly(5.5, 13.75, 10.5, 13.75));
                    g.draw(poly(8, 11, 8, 13.75));
                    break;
                case CHECK:
                    g.draw(poly(3.5, 8.5, 6.5, 11.5, 12.5, 4.5));
                    break;
                case CROSS:
                    g.draw(poly(4, 4, 12, 12));
                    g.draw(poly(12, 4, 4, 12));
                    break;
                case SEARCH:
                    g.draw(new Ellipse2D.Double(2.5, 2.5, 8, 8));
                    g.draw(poly(9.5, 9.5, 13.5, 13.5));
                    break;
                case FOLDER: {
                    g.setColor(blend(ACCENT, BG, 0.62f));
                    g.fill(closed(1.25, 3.75, 1.75, 2.75, 6.1, 2.75, 7.6, 4.25, 14.25, 4.25, 14.75, 5, 14.75, 12.5, 1.25, 12.5));
                    g.setColor(ACCENT);
                    g.fill(new RoundRectangle2D.Double(1.25, 5.75, 13.5, 7.75, 2.5, 2.5));
                    g.setColor(new Color(255, 255, 255, 46));
                    g.draw(new Line2D.Double(2.5, 6.6, 13.5, 6.6));
                    break;
                }
                case SHARE: {
                    g.setColor(alpha(ACCENT, 46));
                    g.fill(new RoundRectangle2D.Double(0.25, 0.25, 15.5, 15.5, 7, 7));
                    g.setColor(alpha(ACCENT, 110));
                    g.setStroke(new BasicStroke(1f));
                    g.draw(new RoundRectangle2D.Double(0.5, 0.5, 15, 15, 7, 7));
                    g.translate(2.4, 2.2);
                    g.scale(0.7, 0.7);
                    g.setColor(ACCENT_HOVER);
                    g.setStroke(new BasicStroke(1.9f, BasicStroke.CAP_ROUND, BasicStroke.JOIN_ROUND));
                    g.draw(new RoundRectangle2D.Double(1.75, 8.5, 12.5, 5, 3, 3));
                    g.draw(poly(2.25, 8.75, 4.25, 3, 11.75, 3, 13.75, 8.75));
                    g.fill(new Ellipse2D.Double(10.2, 10, 2, 2));
                    break;
                }
                case FILE: {
                    Shape page = closed(3, 1.25, 9.75, 1.25, 13, 4.5, 13, 14.75, 3, 14.75);
                    g.setColor(SURFACE_3);
                    g.fill(page);
                    g.setStroke(new BasicStroke(1.1f, BasicStroke.CAP_ROUND, BasicStroke.JOIN_ROUND));
                    g.setColor(INK_FAINT);
                    g.draw(page);
                    g.draw(poly(9.75, 1.25, 9.75, 4.5, 13, 4.5));
                    g.setColor(fg == null ? LINE_HOVER : fg);
                    g.fill(new RoundRectangle2D.Double(5, 9, 6, 3, 1.6, 1.6));
                    break;
                }
                default:
                    g.draw(new Rectangle2D.Double(3, 3, 10, 10));
            }
        }
    }
}
