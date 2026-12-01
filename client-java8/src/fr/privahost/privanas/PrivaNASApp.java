package fr.privahost.privanas;

import java.awt.*;
import java.awt.datatransfer.DataFlavor;
import java.awt.event.*;
import java.awt.geom.RoundRectangle2D;
import java.io.*;
import java.net.*;
import java.net.HttpURLConnection;
import java.net.SocketTimeoutException;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.nio.file.attribute.PosixFilePermissions;
import java.text.SimpleDateFormat;
import java.time.Duration;
import java.util.*;
import java.util.List;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicInteger;
import javax.swing.*;
import javax.swing.border.AbstractBorder;
import javax.swing.border.CompoundBorder;
import javax.swing.border.EmptyBorder;
import javax.swing.border.MatteBorder;
import javax.swing.table.*;

/**
 * PrivaNAS — application de bureau en un seul fichier .jar (Windows, macOS, Linux).
 * Trouve le NAS sur le réseau, se jumelle avec un compte, puis permet de parcourir,
 * envoyer, télécharger et ouvrir les fichiers, et de monter un partage SMB.
 *
 * Aucune dépendance : uniquement la bibliothèque standard Java 11+.
 * Powered by PrivaHost — https://privahost.fr
 */
public final class PrivaNASApp {

    static final String VERSION = "1.1.1";
    static final Color ACCENT = Theme.ACCENT;
    static final Color MUTED = Theme.INK_SOFT;

    public static void main(String[] args) {
        System.setProperty("apple.awt.application.name", "PrivaNAS");
        System.setProperty("apple.laf.useScreenMenuBar", "true");
        System.setProperty("apple.awt.application.appearance", "NSAppearanceNameDarkAqua");
        System.setProperty("awt.useSystemAAFontSettings", "on");
        System.setProperty("swing.aatext", "true");
        SwingUtilities.invokeLater(() -> {
            Theme.install();
            new PrivaNASApp().start();
        });
    }

    /* ================================================================== */
    /* État                                                                */
    /* ================================================================== */

    private final Api api = new Api();
    private Conn conn;
    private JFrame frame;
    private final CardLayout cards = new CardLayout();
    private final JPanel root = new JPanel(cards);

    // Écran de connexion
    private final DefaultListModel<Found> foundModel = new DefaultListModel<>();
    private final JTextField urlField = new JTextField();
    private final JTextField userField = new JTextField();
    private final JPasswordField passField = new JPasswordField();
    private final JLabel loginStatus = new JLabel(" ");
    private JButton pairBtn;
    private JList<Found> foundList;
    private boolean scanning;

    // Navigateur de fichiers
    private String cwd = "/";
    private boolean cwdWritable = false;
    private boolean loading = false;
    private final Deque<String> history = new ArrayDeque<>();
    private final FileTableModel model = new FileTableModel();
    private final JTable table = new JTable(model) {
        private static final long serialVersionUID = 1L;

        @Override
        protected void paintComponent(Graphics g) {
            super.paintComponent(g);
            if (getRowCount() > 0 || loading) return;
            // État vide, dessiné au centre du tableau
            Graphics2D g2 = (Graphics2D) g.create();
            g2.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
            g2.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
            Rectangle vis = getVisibleRect();
            int cx = vis.x + vis.width / 2, cy = vis.y + Math.max(70, vis.height / 2 - 30);
            new Theme.Glyph("/".equals(cwd) ? Theme.Glyph.DRIVE : Theme.Glyph.FOLDER, 34, Theme.INK_FAINT).paintIcon(this, g2, cx - 17, cy - 44);
            String t1 = "/".equals(cwd) ? "Aucun partage accessible" : "Ce dossier est vide";
            String t2 = cwdWritable ? "Glisse des fichiers ici ou clique sur « Envoyer »." : "/".equals(cwd) ? "Demande à l'administrateur du NAS de t'en ouvrir un." : "";
            g2.setFont(Theme.font(Font.BOLD, 14f));
            g2.setColor(Theme.INK);
            FontMetrics fm = g2.getFontMetrics();
            g2.drawString(t1, cx - fm.stringWidth(t1) / 2, cy + 8);
            g2.setFont(Theme.font(Font.PLAIN, 12.5f));
            g2.setColor(Theme.INK_SOFT);
            fm = g2.getFontMetrics();
            g2.drawString(t2, cx - fm.stringWidth(t2) / 2, cy + 30);
            g2.dispose();
        }
    };
    private final JLabel pathLabel = new JLabel("/");
    private final JLabel statusLabel = new JLabel(" ");
    private final JLabel nasLabel = new JLabel();
    private final JLabel userLabel = new JLabel();
    private final JLabel urlLabel = new JLabel();
    private final JPanel crumbs = new JPanel(new FlowLayout(FlowLayout.LEFT, 0, 0));
    private final DefaultListModel<Item> sharesModel = new DefaultListModel<>();
    private final JList<Item> sharesList = new JList<>(sharesModel);
    private final Map<String, String> shareLabels = new HashMap<>();
    /** Zone « Disques sur ce PC » de la barre latérale (lecteurs montés), remplie par ailleurs. */
    final JPanel disksBox = new JPanel();
    private final JPanel transfersPanel = new JPanel();
    private final ExecutorService transfers = Executors.newFixedThreadPool(2, r -> {
        Thread t = new Thread(r, "transfert");
        t.setDaemon(true);
        return t;
    });

    private void start() {
        frame = new JFrame("PrivaNAS");
        frame.setDefaultCloseOperation(WindowConstants.EXIT_ON_CLOSE);
        frame.setIconImages(Arrays.asList(appIcon(16), appIcon(32), appIcon(64), appIcon(128)));
        frame.setMinimumSize(new Dimension(880, 600));
        frame.setSize(1180, 760);
        frame.setLocationRelativeTo(null);
        frame.getContentPane().setBackground(Theme.BG);
        root.setBackground(Theme.BG);
        root.add(buildLogin(), "login");
        root.add(buildBrowser(), "browser");
        frame.setContentPane(root);
        frame.setVisible(true);

        conn = Conn.load();
        if (conn != null) {
            api.use(conn);
            showBrowser();
        } else {
            frame.setJMenuBar(null);
        cards.show(root, "login");
            discover();
        }
    }

    /* ================================================================== */
    /* Écran de connexion                                                  */
    /* ================================================================== */

    private JComponent buildLogin() {
        Theme.Backdrop page = new Theme.Backdrop(new GridBagLayout());
        page.setBorder(new EmptyBorder(28, 24, 28, 24));

        Theme.Card card = new Theme.Card(new GridBagLayout(), Theme.SURFACE, Theme.LINE, 16);
        card.setBorder(new EmptyBorder(32, 34, 28, 34));

        JLabel sub = Theme.label("Connecte cet ordinateur à ton NAS pour parcourir et envoyer tes fichiers.", Theme.INK_SOFT, Font.PLAIN, 13f);

        // Liste des NAS détectés
        foundList = new JList<Found>(foundModel) {
            private static final long serialVersionUID = 1L;

            @Override
            protected void paintComponent(Graphics g) {
                super.paintComponent(g);
                if (getModel().getSize() > 0) return;
                Graphics2D g2 = (Graphics2D) g.create();
                g2.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
                String t = scanning ? "Recherche des NAS sur le réseau local…" : "Aucun NAS détecté : saisis son adresse ci-dessous.";
                g2.setFont(Theme.font(Font.PLAIN, 12.5f));
                g2.setColor(Theme.INK_FAINT);
                FontMetrics fm = g2.getFontMetrics();
                g2.drawString(t, (getWidth() - fm.stringWidth(t)) / 2, getHeight() / 2 + fm.getAscent() / 2 - 2);
                g2.dispose();
            }
        };
        foundList.setSelectionMode(ListSelectionModel.SINGLE_SELECTION);
        foundList.setBackground(Theme.BG);
        foundList.setFixedCellHeight(54);
        foundList.setCellRenderer(new FoundRenderer());
        installListHover(foundList);
        foundList.addListSelectionListener(e -> {
            Found f = foundList.getSelectedValue();
            if (f != null) urlField.setText(f.url);
        });
        JScrollPane listScroll = Theme.scroll(foundList, Theme.BG);
        Theme.Card listCard = new Theme.Card(new BorderLayout(), Theme.BG, Theme.LINE, 10);
        listCard.setBorder(new EmptyBorder(4, 4, 4, 4));
        listCard.add(listScroll);
        listCard.setPreferredSize(new Dimension(392, 4 * 2 + 3 * 54));

        JButton rescan = Theme.small(Theme.button("Rechercher à nouveau", new Theme.Glyph(Theme.Glyph.REFRESH, 14), Theme.GHOST));
        rescan.addActionListener(e -> discover());
        JPanel listHead = new JPanel(new BorderLayout());
        listHead.setOpaque(false);
        listHead.add(fieldLabel("NAS trouvés sur le réseau"), BorderLayout.WEST);
        listHead.add(rescan, BorderLayout.EAST);

        urlField.putClientProperty(Theme.PLACEHOLDER, "ex. 192.168.1.42");
        userField.putClientProperty(Theme.PLACEHOLDER, "admin, ou ton compte NAS");
        passField.putClientProperty(Theme.PLACEHOLDER, "••••••••");

        pairBtn = Theme.large(Theme.button("Connecter", null, Theme.PRIMARY));
        pairBtn.addActionListener(e -> pair());
        passField.addActionListener(e -> pair());

        loginStatus.setForeground(Theme.INK_SOFT);
        loginStatus.setFont(Theme.font(Font.PLAIN, 12.5f));
        loginStatus.setHorizontalAlignment(SwingConstants.CENTER);

        GridBagConstraints gc = new GridBagConstraints();
        gc.gridx = 0;
        gc.gridy = 0;
        gc.weightx = 1;
        gc.fill = GridBagConstraints.HORIZONTAL;
        gc.anchor = GridBagConstraints.WEST;
        card.add(Theme.brand(26), gc);
        gc.gridy++;
        gc.insets = new Insets(8, 0, 0, 0);
        card.add(sub, gc);
        gc.gridy++;
        gc.insets = new Insets(22, 0, 6, 0);
        card.add(listHead, gc);
        gc.gridy++;
        gc.insets = new Insets(0, 0, 0, 0);
        card.add(listCard, gc);
        Object[][] fields = { { "Adresse du NAS", urlField }, { "Utilisateur (compte NAS ou administrateur)", userField }, { "Mot de passe", passField } };
        for (Object[] f : fields) {
            gc.gridy++;
            gc.insets = new Insets(16, 0, 6, 0);
            card.add(fieldLabel((String) f[0]), gc);
            gc.gridy++;
            gc.insets = new Insets(0, 0, 0, 0);
            card.add((JComponent) f[1], gc);
        }
        gc.gridy++;
        gc.insets = new Insets(24, 0, 0, 0);
        card.add(pairBtn, gc);
        gc.gridy++;
        gc.insets = new Insets(12, 0, 0, 0);
        card.add(loginStatus, gc);

        GridBagConstraints pc = new GridBagConstraints();
        pc.gridx = 0;
        pc.gridy = 0;
        page.add(card, pc);
        pc.gridy = 1;
        pc.insets = new Insets(18, 0, 0, 0);
        page.add(poweredLabel(), pc);
        return Theme.scroll(page, Theme.BG);
    }

    private static JLabel fieldLabel(String text) {
        return Theme.label(text, Theme.INK, Font.BOLD, 12.5f);
    }

    /** Survol de ligne pour une JList (propriété client lue par les rendus). */
    private static void installListHover(JList<?> list) {
        MouseAdapter m = new MouseAdapter() {
            @Override
            public void mouseMoved(MouseEvent e) {
                int i = list.locationToIndex(e.getPoint());
                if (i >= 0 && !list.getCellBounds(i, i).contains(e.getPoint())) i = -1;
                if (!Integer.valueOf(i).equals(list.getClientProperty("privanas.hover"))) {
                    list.putClientProperty("privanas.hover", i);
                    list.repaint();
                }
            }

            @Override
            public void mouseExited(MouseEvent e) {
                list.putClientProperty("privanas.hover", -1);
                list.repaint();
            }
        };
        list.addMouseListener(m);
        list.addMouseMotionListener(m);
    }

    private static boolean hovered(JList<?> list, int index) {
        return Integer.valueOf(index).equals(list.getClientProperty("privanas.hover"));
    }

    /** Ligne de la liste des NAS : pastille serveur, nom, adresse et version. */
    final class FoundRenderer extends JComponent implements ListCellRenderer<Found> {
        private static final long serialVersionUID = 1L;
        private Found value;
        private boolean selected;
        private boolean hover;

        @Override
        public Component getListCellRendererComponent(JList<? extends Found> list, Found v, int index, boolean sel, boolean focus) {
            value = v;
            selected = sel;
            hover = hovered(list, index);
            return this;
        }

        @Override
        protected void paintComponent(Graphics g) {
            if (value == null) return;
            Graphics2D g2 = (Graphics2D) g.create();
            g2.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
            g2.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
            int w = getWidth(), h = getHeight();
            RoundRectangle2D.Float tile = new RoundRectangle2D.Float(2, 2, w - 4, h - 4, 14, 14);
            if (selected) {
                g2.setColor(Theme.ACCENT_SOFT);
                g2.fill(tile);
                g2.setColor(Theme.ACCENT_LINE);
                g2.draw(tile);
            } else if (hover) {
                g2.setColor(Theme.SURFACE_2);
                g2.fill(tile);
            }
            new Theme.Glyph(Theme.Glyph.SHARE, 30).paintIcon(this, g2, 12, (h - 30) / 2);
            g2.setFont(Theme.font(Font.BOLD, 13.5f));
            g2.setColor(Theme.INK);
            FontMetrics fm = g2.getFontMetrics();
            g2.drawString(value.hostname, 54, h / 2 - 3);
            g2.setFont(Theme.font(Font.PLAIN, 12f));
            g2.setColor(Theme.INK_SOFT);
            String sub = value.url.replace("http://", "") + (value.version.isEmpty() ? "" : "  ·  v" + value.version);
            g2.drawString(sub, 54, h / 2 + fm.getDescent() + 10);
            if (selected) new Theme.Glyph(Theme.Glyph.CHECK, 16, Theme.ACCENT).paintIcon(this, g2, w - 30, (h - 16) / 2);
            g2.dispose();
        }
    }

    private static JLabel poweredLabel() {
        JLabel l = new JLabel("<html>Powered by <span style='color:#4C86FF'>PrivaHost</span> · v" + VERSION + "</html>");
        l.setForeground(Theme.INK_FAINT);
        l.setFont(Theme.font(Font.PLAIN, 12f));
        l.setCursor(Cursor.getPredefinedCursor(Cursor.HAND_CURSOR));
        l.addMouseListener(new MouseAdapter() {
            @Override
            public void mouseClicked(MouseEvent e) {
                openUri("https://privahost.fr");
            }
        });
        return l;
    }

    /** Balaye le /24 de la machine à la recherche de NAS PrivaNAS (GET /api/auth/status). */
    private void discover() {
        foundModel.clear();
        scanning = true;
        if (foundList != null) foundList.repaint();
        loginStatus.setForeground(Theme.INK_SOFT);
        loginStatus.setText("Recherche des NAS sur le réseau local…");
        new SwingWorker<List<Found>, Found>() {
            @Override
            protected List<Found> doInBackground() throws Exception {
                String prefix = localPrefix();
                List<Found> out = new ArrayList<>();
                if (prefix == null) return out;
                ExecutorService pool = Executors.newFixedThreadPool(48);
                List<Future<Found>> fs = new ArrayList<>();
                for (int i = 1; i <= 254; i++) {
                    final String url = "http://" + prefix + i;
                    fs.add(pool.submit(() -> probe(url)));
                }
                for (Future<Found> f : fs) {
                    try {
                        Found x = f.get(4, TimeUnit.SECONDS);
                        if (x != null) {
                            out.add(x);
                            publish(x);
                        }
                    } catch (Exception ignored) {
                        // hôte muet
                    }
                }
                pool.shutdownNow();
                return out;
            }

            @Override
            protected void process(List<Found> chunks) {
                for (Found f : chunks) foundModel.addElement(f);
            }

            @Override
            protected void done() {
                scanning = false;
                if (foundList != null) foundList.repaint();
                try {
                    List<Found> r = get();
                    loginStatus.setText(r.isEmpty() ? "Aucun NAS trouvé : saisis son adresse (ex. 192.168.1.42)." : r.size() + " NAS trouvé(s). Sélectionne-le puis connecte-toi.");
                    if (r.size() == 1 && urlField.getText().isEmpty()) urlField.setText(r.get(0).url);
                } catch (Exception e) {
                    loginStatus.setText("Recherche impossible : saisis l'adresse du NAS.");
                }
            }
        }.execute();
    }

    static Found probe(String url) {
        try {
            Http.Resp r = Http.call("GET", url + "/api/auth/status", null, null, 700, 1500, null, 0, null);
            if (r.status != 200) return null;
            Object v = Json.parse(r.body);
            if (!(v instanceof Map)) return null;
            Map<?, ?> m = (Map<?, ?>) v;
            boolean nas = "privanas".equals(m.get("product")) || m.containsKey("setup_required");
            if (!nas) return null;
            return new Found(url, str(m.get("hostname"), "PrivaNAS"), str(m.get("version"), ""));
        } catch (Exception e) {
            return null;
        }
    }

    private static String localPrefix() {
        try (DatagramSocket s = new DatagramSocket()) {
            s.connect(InetAddress.getByName("192.0.2.1"), 80);
            InetAddress a = s.getLocalAddress();
            if (!(a instanceof Inet4Address) || a.isAnyLocalAddress()) return null;
            byte[] b = a.getAddress();
            return (b[0] & 255) + "." + (b[1] & 255) + "." + (b[2] & 255) + ".";
        } catch (Exception e) {
            return null;
        }
    }

    private void pair() {
        String url = normalizeUrl(urlField.getText());
        String user = userField.getText().trim();
        char[] pw = passField.getPassword();
        if (url.isEmpty() || user.isEmpty() || pw.length == 0) {
            loginStatus.setForeground(Theme.WARN);
            loginStatus.setText("Adresse, utilisateur et mot de passe sont obligatoires.");
            return;
        }
        pairBtn.setEnabled(false);
        pairBtn.setText("Connexion…");
        loginStatus.setForeground(Theme.INK_SOFT);
        loginStatus.setText("Connexion…");
        new SwingWorker<Conn, Void>() {
            @Override
            protected Conn doInBackground() throws Exception {
                Map<String, Object> body = new LinkedHashMap<>();
                body.put("username", user);
                body.put("password", new String(pw));
                body.put("name", computerName());
                body.put("platform", platform());
                Map<?, ?> v = api.pair(url, body);
                Conn c = new Conn(url, str(v.get("token"), ""), str(v.get("hostname"), "PrivaNAS"), user, str(v.get("role"), "user"));
                if (c.token.isEmpty()) throw new IOException("Le NAS n'a pas fourni de jeton");
                c.save();
                return c;
            }

            @Override
            protected void done() {
                char[] smbPw = pw.clone();
                Arrays.fill(pw, '\0');
                passField.setText("");
                pairBtn.setEnabled(true);
                pairBtn.setText("Connecter");
                try {
                    conn = get();
                    api.use(conn);
                    loginStatus.setText(" ");
                    showBrowser();
                    // Les partages apparaissent comme des disques sur ce PC dès la connexion.
                    if ("admin".equals(conn.role)) {
                        Arrays.fill(smbPw, '\0');
                        SwingUtilities.invokeLater(() -> promptMount(true));
                    } else {
                        mountDisks(conn.user, smbPw);
                    }
                    return;
                } catch (ExecutionException e) {
                    loginStatus.setForeground(Theme.DANGER);
                    loginStatus.setText(message(e.getCause()));
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
                Arrays.fill(smbPw, '\0');
            }
        }.execute();
    }

    /* ================================================================== */
    /* Navigateur de fichiers                                              */
    /* ================================================================== */

    private Action backAct, homeAct, refreshAct, mkdirAct, uploadAct, downloadAct, openAct, renameAct, deleteAct, mountAct;

    private JComponent buildBrowser() {
        JPanel p = new JPanel(new BorderLayout());
        p.setBackground(Theme.BG);

        backAct = act("Retour", "Dossier précédent (Retour arrière)", Theme.Glyph.BACK, this::goBack);
        homeAct = act("Accueil", "Liste des partages", Theme.Glyph.HOME, () -> navigate("/", true));
        refreshAct = act("Actualiser", "Recharger le dossier (F5)", Theme.Glyph.REFRESH, this::refresh);
        mkdirAct = act("Nouveau dossier", "Créer un dossier ici", Theme.Glyph.FOLDER_PLUS, this::mkdir);
        uploadAct = act("Envoyer", "Envoyer des fichiers ou dossiers dans ce dossier", Theme.Glyph.UPLOAD, this::chooseUpload);
        downloadAct = act("Télécharger", "Télécharger la sélection dans Téléchargements", Theme.Glyph.DOWNLOAD, this::downloadSelection);
        openAct = act("Ouvrir", "Ouvrir avec l'application par défaut (Entrée)", Theme.Glyph.OPEN, this::openSelection);
        renameAct = act("Renommer", "Renommer l'élément sélectionné (F2)", Theme.Glyph.RENAME, this::renameSelection);
        deleteAct = act("Supprimer", "Supprimer la sélection (Suppr)", Theme.Glyph.TRASH, this::deleteSelection);
        mountAct = act("Disques sur ce PC", "Monter les partages du NAS comme disques sur cet ordinateur", Theme.Glyph.DRIVE, () -> promptMount(false));

        // Barre d'actions (passe à la ligne si la fenêtre est étroite)
        JPanel actions = new JPanel(new WrapLayout(FlowLayout.LEFT, 6, 4));
        actions.setOpaque(false);
        actions.setBorder(new EmptyBorder(-4, -6, -4, 0));
        actions.add(Theme.iconOnly(Theme.button(backAct, Theme.GHOST)));
        actions.add(Theme.iconOnly(Theme.button(homeAct, Theme.GHOST)));
        actions.add(Theme.iconOnly(Theme.button(refreshAct, Theme.GHOST)));
        actions.add(divider());
        actions.add(Theme.button(uploadAct, Theme.PRIMARY));
        actions.add(Theme.button(mkdirAct, Theme.SECONDARY));
        actions.add(Theme.button(downloadAct, Theme.SECONDARY));
        actions.add(divider());
        actions.add(Theme.button(openAct, Theme.SECONDARY));
        actions.add(Theme.button(renameAct, Theme.SECONDARY));
        actions.add(Theme.button(deleteAct, Theme.DANGER_BTN));
        actions.add(divider());
        actions.add(Theme.button(mountAct, Theme.SECONDARY));

        // En-tête : fil d'Ariane, titre, actions
        JPanel header = new JPanel();
        header.setLayout(new BoxLayout(header, BoxLayout.Y_AXIS));
        header.setOpaque(false);
        header.setBorder(new EmptyBorder(20, 26, 14, 26));
        crumbs.setOpaque(false);
        pathLabel.setFont(Theme.font(Font.BOLD, 24f));
        pathLabel.setForeground(Theme.INK);
        for (JComponent c : new JComponent[] { crumbs, pathLabel, actions }) c.setAlignmentX(0);
        crumbs.setMaximumSize(new Dimension(Integer.MAX_VALUE, 22));
        actions.setMaximumSize(new Dimension(Integer.MAX_VALUE, Integer.MAX_VALUE));
        header.add(crumbs);
        header.add(Box.createVerticalStrut(4));
        header.add(pathLabel);
        header.add(Box.createVerticalStrut(14));
        header.add(actions);

        table.setRowHeight(30);
        table.setShowGrid(false);
        table.setIntercellSpacing(new Dimension(0, 0));
        table.setAutoCreateRowSorter(true);
        table.setFillsViewportHeight(true);
        table.setBackground(Theme.SURFACE);
        table.setForeground(Theme.INK);
        table.setSelectionBackground(Theme.SELECTION);
        table.setSelectionForeground(Theme.INK);
        table.setFont(Theme.font(Font.PLAIN, 13f));
        table.getColumnModel().getColumn(0).setPreferredWidth(460);
        table.getColumnModel().getColumn(1).setPreferredWidth(110);
        table.getColumnModel().getColumn(2).setPreferredWidth(170);
        table.getColumnModel().getColumn(0).setCellRenderer(new NameRenderer());
        table.getColumnModel().getColumn(1).setCellRenderer(new TextRenderer(SwingConstants.RIGHT));
        table.getColumnModel().getColumn(2).setCellRenderer(new TextRenderer(SwingConstants.LEFT));
        JTableHeader th = table.getTableHeader();
        th.setDefaultRenderer(new HeaderRenderer());
        th.setBackground(Theme.SURFACE);
        th.setReorderingAllowed(false);
        MouseAdapter hover = new MouseAdapter() {
            @Override
            public void mouseMoved(MouseEvent e) {
                setHoverRow(table.rowAtPoint(e.getPoint()));
            }

            @Override
            public void mouseExited(MouseEvent e) {
                setHoverRow(-1);
            }
        };
        table.addMouseMotionListener(hover);
        table.addMouseListener(hover);
        table.addMouseListener(new MouseAdapter() {
            @Override
            public void mouseClicked(MouseEvent e) {
                if (e.getClickCount() == 2 && SwingUtilities.isLeftMouseButton(e)) openSelection();
            }

            @Override
            public void mousePressed(MouseEvent e) {
                popup(e);
            }

            @Override
            public void mouseReleased(MouseEvent e) {
                popup(e);
            }

            private void popup(MouseEvent e) {
                if (!e.isPopupTrigger()) return;
                int r = table.rowAtPoint(e.getPoint());
                if (r >= 0 && !table.isRowSelected(r)) table.setRowSelectionInterval(r, r);
                JPopupMenu m = new JPopupMenu();
                for (Action a : new Action[] { openAct, downloadAct, renameAct, deleteAct }) m.add(a);
                m.addSeparator();
                m.add(mkdirAct);
                m.add(uploadAct);
                m.show(table, e.getX(), e.getY());
            }
        });
        table.getSelectionModel().addListSelectionListener(e -> updateActions());
        table.getInputMap().put(KeyStroke.getKeyStroke(KeyEvent.VK_ENTER, 0), "ouvrir");
        table.getActionMap().put("ouvrir", openAct);
        table.getInputMap().put(KeyStroke.getKeyStroke(KeyEvent.VK_DELETE, 0), "supprimer");
        table.getActionMap().put("supprimer", deleteAct);
        table.getInputMap().put(KeyStroke.getKeyStroke(KeyEvent.VK_BACK_SPACE, 0), "retour");
        table.getActionMap().put("retour", backAct);
        table.getInputMap().put(KeyStroke.getKeyStroke(KeyEvent.VK_F2, 0), "renommer");
        table.getActionMap().put("renommer", renameAct);
        table.getInputMap().put(KeyStroke.getKeyStroke(KeyEvent.VK_F5, 0), "actualiser");
        table.getActionMap().put("actualiser", refreshAct);

        // Glisser-déposer depuis l'explorateur / le Finder pour envoyer.
        TransferHandler dnd = new TransferHandler() {
            @Override
            public boolean canImport(TransferSupport s) {
                return cwdWritable && s.isDataFlavorSupported(DataFlavor.javaFileListFlavor);
            }

            @Override
            @SuppressWarnings("unchecked")
            public boolean importData(TransferSupport s) {
                try {
                    List<File> files = (List<File>) s.getTransferable().getTransferData(DataFlavor.javaFileListFlavor);
                    upload(files, cwd, false);
                    return true;
                } catch (Exception e) {
                    error(message(e));
                    return false;
                }
            }
        };
        table.setTransferHandler(dnd);
        JScrollPane sp = Theme.scroll(table, Theme.SURFACE);
        sp.setTransferHandler(dnd);
        Theme.Card tableCard = new Theme.Card(new BorderLayout(), Theme.SURFACE, Theme.LINE, 14);
        tableCard.setBorder(new EmptyBorder(6, 6, 6, 6));
        tableCard.add(sp);
        JPanel center = new JPanel(new BorderLayout());
        center.setOpaque(false);
        center.setBorder(new EmptyBorder(0, 26, 0, 26));
        center.add(tableCard);

        // Bas : transferts en cours + barre d'état
        JPanel bottom = new JPanel(new BorderLayout());
        bottom.setOpaque(false);
        transfersPanel.setLayout(new BoxLayout(transfersPanel, BoxLayout.Y_AXIS));
        transfersPanel.setOpaque(false);
        transfersPanel.setBorder(new EmptyBorder(8, 28, 0, 28));
        bottom.add(transfersPanel, BorderLayout.NORTH);
        JPanel status = new JPanel(new BorderLayout());
        status.setOpaque(false);
        status.setBorder(new EmptyBorder(10, 28, 12, 28));
        statusLabel.setForeground(Theme.INK_SOFT);
        statusLabel.setFont(Theme.font(Font.PLAIN, 12.5f));
        statusLabel.setIcon(Theme.dot(Theme.OK, 9));
        statusLabel.setIconTextGap(8);
        status.add(statusLabel, BorderLayout.WEST);
        status.add(poweredLabel(), BorderLayout.EAST);
        bottom.add(status, BorderLayout.SOUTH);

        JPanel main = new JPanel(new BorderLayout());
        main.setOpaque(false);
        main.add(header, BorderLayout.NORTH);
        main.add(center, BorderLayout.CENTER);
        main.add(bottom, BorderLayout.SOUTH);

        p.add(buildSidebar(), BorderLayout.WEST);
        p.add(main, BorderLayout.CENTER);
        return p;
    }

    /** Barre latérale : marque, NAS connecté, partages, disques sur ce PC, interface web, déconnexion. */
    private JComponent buildSidebar() {
        JPanel side = new JPanel(new BorderLayout(0, 8)) {
            private static final long serialVersionUID = 1L;

            @Override
            protected void paintComponent(Graphics g) {
                g.setColor(Theme.SURFACE);
                g.fillRect(0, 0, getWidth(), getHeight());
                g.setColor(Theme.LINE);
                g.fillRect(getWidth() - 1, 0, 1, getHeight());
            }
        };
        side.setPreferredSize(new Dimension(252, 0));
        side.setBorder(new EmptyBorder(20, 14, 14, 15));

        // Haut : marque + carte du NAS
        JPanel top = new JPanel();
        top.setOpaque(false);
        top.setLayout(new BoxLayout(top, BoxLayout.Y_AXIS));
        JComponent brand = Theme.brand(19);
        brand.setBorder(new EmptyBorder(0, 8, 0, 0));
        Theme.Card nasCard = new Theme.Card(new GridBagLayout(), Theme.SURFACE_2, Theme.LINE, 10);
        nasCard.setBorder(new EmptyBorder(10, 12, 10, 12));
        nasLabel.setFont(Theme.font(Font.BOLD, 13.5f));
        nasLabel.setForeground(Theme.INK);
        nasLabel.setIcon(Theme.dot(Theme.OK, 10));
        nasLabel.setIconTextGap(8);
        userLabel.setFont(Theme.font(Font.PLAIN, 12f));
        userLabel.setForeground(Theme.INK_SOFT);
        urlLabel.setFont(Theme.font(Font.PLAIN, 12f));
        urlLabel.setForeground(Theme.INK_FAINT);
        GridBagConstraints gc = new GridBagConstraints();
        gc.gridx = 0;
        gc.weightx = 1;
        gc.fill = GridBagConstraints.HORIZONTAL;
        gc.gridy = 0;
        nasCard.add(nasLabel, gc);
        gc.gridy = 1;
        gc.insets = new Insets(4, 18, 0, 0);
        nasCard.add(userLabel, gc);
        gc.gridy = 2;
        gc.insets = new Insets(1, 18, 0, 0);
        nasCard.add(urlLabel, gc);
        JLabel sharesTitle = Theme.section("Partages");
        for (JComponent c : new JComponent[] { brand, nasCard, sharesTitle }) c.setAlignmentX(0);
        nasCard.setMaximumSize(new Dimension(Integer.MAX_VALUE, nasCard.getPreferredSize().height));
        top.add(brand);
        top.add(Box.createVerticalStrut(18));
        top.add(nasCard);
        top.add(Box.createVerticalStrut(20));
        top.add(sharesTitle);

        // Milieu : partages cliquables
        sharesList.setBackground(Theme.SURFACE);
        sharesList.setFixedCellHeight(36);
        sharesList.setSelectionMode(ListSelectionModel.SINGLE_SELECTION);
        sharesList.setCellRenderer(new ShareRenderer());
        installListHover(sharesList);
        sharesList.addMouseListener(new MouseAdapter() {
            @Override
            public void mouseReleased(MouseEvent e) {
                if (!SwingUtilities.isLeftMouseButton(e)) return;
                int i = sharesList.locationToIndex(e.getPoint());
                if (i >= 0 && sharesList.getCellBounds(i, i).contains(e.getPoint())) openShare(sharesModel.get(i));
            }
        });
        sharesList.getInputMap().put(KeyStroke.getKeyStroke(KeyEvent.VK_ENTER, 0), "ouvrirPartage");
        sharesList.getActionMap().put("ouvrirPartage", new AbstractAction() {
            private static final long serialVersionUID = 1L;

            @Override
            public void actionPerformed(ActionEvent e) {
                Item it = sharesList.getSelectedValue();
                if (it != null) openShare(it);
            }
        });
        JScrollPane shareScroll = Theme.scroll(sharesList, Theme.SURFACE);
        shareScroll.setBorder(new EmptyBorder(6, 0, 0, 0));

        // Bas : disques montés sur ce PC + liens
        JPanel bottom = new JPanel();
        bottom.setOpaque(false);
        bottom.setLayout(new BoxLayout(bottom, BoxLayout.Y_AXIS));
        JLabel disksTitle = Theme.section("Disques sur ce PC");
        disksBox.setLayout(new BoxLayout(disksBox, BoxLayout.Y_AXIS));
        disksBox.setOpaque(false);
        disksBox.setBorder(new EmptyBorder(6, 0, 0, 0));
        JSeparator sep = new JSeparator();
        JButton web = Theme.button("Interface web", new Theme.Glyph(Theme.Glyph.GLOBE, 16), Theme.GHOST);
        web.setToolTipText("Ouvrir l'interface web du NAS dans le navigateur");
        web.addActionListener(e -> {
            if (conn != null) openUri(conn.url);
        });
        JButton logout = Theme.button("Déconnecter", new Theme.Glyph(Theme.Glyph.LOGOUT, 16), Theme.GHOST);
        logout.setToolTipText("Déconnecter cet ordinateur du NAS (révoque son jeton)");
        logout.addActionListener(e -> forget());
        for (JComponent c : new JComponent[] { disksTitle, disksBox, sep, web, logout }) c.setAlignmentX(0);
        for (JButton b : new JButton[] { web, logout }) {
            b.setHorizontalAlignment(SwingConstants.LEFT);
            b.setBorder(new EmptyBorder(8, 10, 8, 10));
            b.setMaximumSize(new Dimension(Integer.MAX_VALUE, b.getPreferredSize().height));
        }
        sep.setMaximumSize(new Dimension(Integer.MAX_VALUE, 9));
        bottom.add(disksTitle);
        bottom.add(disksBox);
        bottom.add(Box.createVerticalStrut(12));
        bottom.add(sep);
        bottom.add(Box.createVerticalStrut(6));
        bottom.add(web);
        bottom.add(Box.createVerticalStrut(2));
        bottom.add(logout);

        side.add(top, BorderLayout.NORTH);
        side.add(shareScroll, BorderLayout.CENTER);
        side.add(bottom, BorderLayout.SOUTH);
        return side;
    }

    /**
     * Panneau « Disques sur ce PC » de la barre latérale (BoxLayout vertical, transparent, vide
     * au départ) : y ajouter les lecteurs montés, puis revalidate() / repaint().
     */
    JPanel diskPanel() {
        return disksBox;
    }

    private static JComponent divider() {
        JComponent d = new JComponent() {
            private static final long serialVersionUID = 1L;

            @Override
            protected void paintComponent(Graphics g) {
                g.setColor(Theme.LINE_STRONG);
                g.fillRect(getWidth() / 2, 7, 1, getHeight() - 14);
            }
        };
        d.setPreferredSize(new Dimension(9, 34));
        return d;
    }

    private void setHoverRow(int r) {
        Object old = table.getClientProperty("privanas.hoverRow");
        if (Integer.valueOf(r).equals(old)) return;
        table.putClientProperty("privanas.hoverRow", r);
        table.repaint();
    }

    private void openShare(Item it) {
        String target = "/".equals(it.name) ? "/" : "/" + it.name;
        if (!target.equals(cwd)) navigate(target, true);
    }

    private static Action act(String name, String tip, Runnable r) {
        Action a = new AbstractAction(name) {
            private static final long serialVersionUID = 1L;

            @Override
            public void actionPerformed(ActionEvent e) {
                if (isEnabled()) r.run();
            }
        };
        a.putValue(Action.SHORT_DESCRIPTION, tip);
        return a;
    }

    private static Action act(String name, String tip, int glyph, Runnable r) {
        Action a = act(name, tip, r);
        a.putValue(Action.SMALL_ICON, new Theme.Glyph(glyph, 16));
        return a;
    }

    private static JMenuItem menuItem(String name, Runnable r) {
        JMenuItem i = new JMenuItem(name);
        i.addActionListener(e -> r.run());
        return i;
    }

    /** Barre de menus (dans la barre du haut de l'écran sur macOS). */
    private JMenuBar buildMenuBar() {
        JMenuBar mb = new JMenuBar();
        JMenu files = new JMenu("Fichiers");
        for (Action a : new Action[] { uploadAct, downloadAct, mkdirAct }) files.add(a);
        files.addSeparator();
        files.add(menuItem("Ouvrir le dossier Téléchargements", () -> openPath(downloadsDir())));
        files.addSeparator();
        files.add(menuItem("Quitter", () -> System.exit(0)));
        JMenu nas = new JMenu("NAS");
        nas.add(refreshAct);
        nas.add(mountAct);
        nas.add(menuItem("Ouvrir l'interface web du NAS", () -> openUri(conn.url)));
        nas.addSeparator();
        nas.add(menuItem("Déconnecter cet ordinateur", this::forget));
        JMenu help = new JMenu("Aide");
        help.add(menuItem("PrivaHost", () -> openUri("https://privahost.fr")));
        help.add(menuItem("À propos", () -> JOptionPane.showMessageDialog(frame,
                "PrivaNAS " + VERSION + "\nApplication de fichiers pour NAS PrivaNAS\n\nPowered by PrivaHost — https://privahost.fr\nJava " + System.getProperty("java.version"),
                "À propos", JOptionPane.INFORMATION_MESSAGE, new ImageIcon(appIcon(48)))));
        mb.add(files);
        mb.add(nas);
        mb.add(help);
        return mb;
    }

    private void showBrowser() {
        if (frame.getJMenuBar() == null) frame.setJMenuBar(buildMenuBar());
        nasLabel.setText(conn.hostname);
        userLabel.setText(conn.user + ("admin".equals(conn.role) ? " · administrateur" : ""));
        urlLabel.setText(conn.url.replaceFirst("^https?://", ""));
        urlLabel.setToolTipText(conn.url);
        frame.setTitle("PrivaNAS — " + conn.hostname);
        cards.show(root, "browser");
        history.clear();
        navigate("/", false);
        refreshDisks();
    }

    private void navigate(String path, boolean remember) {
        if (remember && !path.equals(cwd)) history.push(cwd);
        String target = path;
        status("Chargement…");
        loading = true;
        new SwingWorker<Map<?, ?>, Void>() {
            @Override
            protected Map<?, ?> doInBackground() throws Exception {
                return api.list(target);
            }

            @Override
            protected void done() {
                loading = false;
                table.repaint();
                try {
                    Map<?, ?> v = get();
                    cwd = target;
                    cwdWritable = !"/".equals(target) && Boolean.TRUE.equals(v.get("writable"));
                    List<Item> items = new ArrayList<>();
                    Object es = v.get("entries");
                    if (es instanceof List) {
                        for (Object o : (List<?>) es) if (o instanceof Map) items.add(Item.of((Map<?, ?>) o));
                    }
                    items.sort((a, b) -> a.dir != b.dir ? (a.dir ? -1 : 1) : a.label().compareToIgnoreCase(b.label()));
                    model.set(items);
                    if ("/".equals(target)) rebuildShares(items);
                    updateLocation();
                    long files = items.stream().filter(i -> !i.dir).count();
                    status(items.size() + " élément(s)" + (files > 0 ? " · " + files + " fichier(s)" : "") + (cwdWritable || "/".equals(cwd) ? "" : " · lecture seule"));
                    updateActions();
                } catch (ExecutionException e) {
                    syncShareSelection();
                    handleError(e.getCause());
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        }.execute();
    }

    private static String displayPath(String p) {
        return p.replaceFirst("^/~homes", "/Dossiers personnels").replaceFirst("^/~", "/Mon dossier");
    }

    /* ---------- Barre latérale et fil d'Ariane ---------- */

    private void rebuildShares(List<Item> rootItems) {
        sharesModel.clear();
        shareLabels.clear();
        Item all = new Item();
        all.name = "/";
        all.label = "Tous les partages";
        all.dir = true;
        sharesModel.addElement(all);
        for (Item it : rootItems) {
            if (!it.dir) continue;
            sharesModel.addElement(it);
            shareLabels.put(it.name, it.label());
        }
    }

    private void syncShareSelection() {
        String first = "/".equals(cwd) ? "/" : cwd.substring(1).split("/")[0];
        for (int i = 0; i < sharesModel.size(); i++) {
            if (sharesModel.get(i).name.equals(first)) {
                sharesList.setSelectedIndex(i);
                sharesList.ensureIndexIsVisible(i);
                return;
            }
        }
        sharesList.clearSelection();
    }

    private String shareLabel(String name) {
        String l = shareLabels.get(name);
        if (l != null) return l;
        return "~".equals(name) ? "Mon dossier" : "~homes".equals(name) ? "Dossiers personnels" : name;
    }

    /** Met à jour le titre, le fil d'Ariane cliquable et la sélection de la barre latérale. */
    private void updateLocation() {
        List<String[]> segs = new ArrayList<>(); // {libellé, chemin}
        if (!"/".equals(cwd)) {
            StringBuilder acc = new StringBuilder();
            for (String part : cwd.substring(1).split("/")) {
                if (part.isEmpty()) continue;
                acc.append('/').append(part);
                segs.add(new String[] { segs.isEmpty() ? shareLabel(part) : part, acc.toString() });
            }
        }
        pathLabel.setText(segs.isEmpty() ? "Partages" : segs.get(segs.size() - 1)[0]);
        pathLabel.setToolTipText(displayPath(cwd));
        crumbs.removeAll();
        crumbs.add(crumb("Partages", "/", segs.isEmpty()));
        int n = segs.size();
        for (int i = 0; i < n; i++) {
            if (n > 4 && i > 0 && i < n - 3) {
                if (i == 1) {
                    crumbs.add(crumbSeparator());
                    crumbs.add(Theme.label("…", Theme.INK_FAINT, Font.PLAIN, 12.5f));
                }
                continue;
            }
            crumbs.add(crumbSeparator());
            crumbs.add(crumb(segs.get(i)[0], segs.get(i)[1], i == n - 1));
        }
        crumbs.revalidate();
        crumbs.repaint();
        syncShareSelection();
    }

    private static JLabel crumbSeparator() {
        JLabel l = new JLabel(new Theme.Glyph(Theme.Glyph.CHEVRON_RIGHT, 12, Theme.INK_FAINT));
        l.setBorder(new EmptyBorder(0, 5, 0, 5));
        return l;
    }

    private JLabel crumb(String label, String path, boolean current) {
        JLabel l = Theme.label(label, current ? Theme.INK : Theme.INK_SOFT, current ? Font.BOLD : Font.PLAIN, 12.5f);
        if (current) return l;
        l.setCursor(Cursor.getPredefinedCursor(Cursor.HAND_CURSOR));
        l.setToolTipText(displayPath(path));
        l.addMouseListener(new MouseAdapter() {
            @Override
            public void mouseClicked(MouseEvent e) {
                navigate(path, true);
            }

            @Override
            public void mouseEntered(MouseEvent e) {
                l.setForeground(Theme.ACCENT_HOVER);
            }

            @Override
            public void mouseExited(MouseEvent e) {
                l.setForeground(Theme.INK_SOFT);
            }
        });
        return l;
    }

    private void refresh() {
        navigate(cwd, false);
    }

    private void goBack() {
        if (!history.isEmpty()) {
            navigate(history.pop(), false);
        } else if (!"/".equals(cwd)) {
            navigate(parent(cwd), false);
        }
    }

    private static String parent(String p) {
        int i = p.replaceAll("/+$", "").lastIndexOf('/');
        return i <= 0 ? "/" : p.substring(0, i);
    }

    private String child(String name) {
        return ("/".equals(cwd) ? "" : cwd.replaceAll("/+$", "")) + "/" + name;
    }

    private List<Item> selection() {
        List<Item> out = new ArrayList<>();
        for (int r : table.getSelectedRows()) out.add(model.get(table.convertRowIndexToModel(r)));
        return out;
    }

    private void updateActions() {
        List<Item> sel = selection();
        boolean atRoot = "/".equals(cwd);
        boolean anyFile = sel.stream().anyMatch(i -> !i.dir);
        backAct.setEnabled(!atRoot || !history.isEmpty());
        mkdirAct.setEnabled(cwdWritable);
        uploadAct.setEnabled(cwdWritable);
        downloadAct.setEnabled(anyFile);
        openAct.setEnabled(sel.size() == 1);
        renameAct.setEnabled(sel.size() == 1 && cwdWritable);
        deleteAct.setEnabled(!sel.isEmpty() && cwdWritable);
        mountAct.setEnabled(conn != null && !mounting);
    }

    /* ---------- Actions ---------- */

    private void openSelection() {
        List<Item> sel = selection();
        if (sel.size() != 1) return;
        Item it = sel.get(0);
        if (it.dir) {
            navigate(child(it.name), true);
            return;
        }
        String remote = child(it.name);
        String local = safeLocalName(it.name);
        if (isExecutable(local)) {
            int r = JOptionPane.showConfirmDialog(frame, "« " + it.name + " » est un programme ou un script : il n'est jamais ouvert directement.\nLe télécharger dans Téléchargements ?",
                    "Fichier exécutable", JOptionPane.YES_NO_OPTION, JOptionPane.WARNING_MESSAGE);
            if (r == JOptionPane.YES_OPTION) download(remote, uniquePath(downloadsDir(), local), false);
            return;
        }
        Path dir = Paths.get(System.getProperty("java.io.tmpdir"), "privanas");
        try {
            Files.createDirectories(dir);
        } catch (IOException e) {
            error(message(e));
            return;
        }
        download(remote, dir.resolve(local), true);
    }

    private void downloadSelection() {
        Path dir = downloadsDir();
        for (Item it : selection()) {
            if (!it.dir) download(child(it.name), uniquePath(dir, safeLocalName(it.name)), false);
        }
    }

    private void download(String remote, Path dest, boolean openAfter) {
        Transfer t = new Transfer("⬇ " + remote.substring(remote.lastIndexOf('/') + 1));
        transfers.submit(() -> {
            Path part = dest.resolveSibling(dest.getFileName() + "." + t.id + ".privanas-part");
            try {
                api.download(remote, part, t::progress);
                Files.move(part, dest, StandardCopyOption.REPLACE_EXISTING);
                t.done("Téléchargé : " + dest);
                if (openAfter) {
                    openPath(dest);
                } else {
                    SwingUtilities.invokeLater(() -> status("Téléchargé dans " + dest.getParent()));
                }
            } catch (Exception e) {
                try {
                    Files.deleteIfExists(part);
                } catch (IOException ignored) {
                    // rien
                }
                t.fail(message(e));
                SwingUtilities.invokeLater(() -> handleError(e));
            }
        });
    }

    private void chooseUpload() {
        JFileChooser fc = new JFileChooser();
        fc.setMultiSelectionEnabled(true);
        fc.setFileSelectionMode(JFileChooser.FILES_AND_DIRECTORIES);
        fc.setDialogTitle("Envoyer dans " + displayPath(cwd));
        if (fc.showOpenDialog(frame) == JFileChooser.APPROVE_OPTION) upload(Arrays.asList(fc.getSelectedFiles()), cwd, false);
    }

    /** Envoie fichiers et dossiers (récursivement). Les fichiers déjà présents sont proposés au remplacement. */
    private void upload(List<File> files, String remoteDir, boolean overwrite) {
        String target = remoteDir;
        transfers.submit(() -> {
            List<File[]> conflicts = new ArrayList<>(); // {fichier local, dossier distant (dans name)}
            List<String> conflictDirs = new ArrayList<>();
            AtomicInteger sent = new AtomicInteger();
            List<String> failed = new ArrayList<>();
            Deque<Object[]> stack = new ArrayDeque<>();
            for (int i = files.size() - 1; i >= 0; i--) stack.push(new Object[] { files.get(i), target });
            Map<String, Set<String>> existing = new HashMap<>();
            try {
                while (!stack.isEmpty()) {
                    Object[] top = stack.pop();
                    File f = (File) top[0];
                    String dir = (String) top[1];
                    String remote = dir.replaceAll("/+$", "") + "/" + f.getName();
                    if (f.isDirectory()) {
                        try {
                            api.mkdir(remote);
                        } catch (IOException ignored) {
                            // existe peut-être déjà
                        }
                        File[] kids = f.listFiles();
                        if (kids == null) {
                            failed.add(f.getName() + " : dossier illisible");
                            continue;
                        }
                        Arrays.sort(kids);
                        for (int i = kids.length - 1; i >= 0; i--) stack.push(new Object[] { kids[i], remote });
                        continue;
                    }
                    if (!overwrite) {
                        Set<String> names = existing.computeIfAbsent(dir, d -> {
                            try {
                                return api.fileNames(d);
                            } catch (IOException e) {
                                return new HashSet<>();
                            }
                        });
                        if (names.contains(f.getName())) {
                            conflicts.add(new File[] { f });
                            conflictDirs.add(dir);
                            continue;
                        }
                    }
                    Transfer t = new Transfer("⬆ " + f.getName());
                    try {
                        int code = api.upload(f.toPath(), remote, overwrite, t::progress);
                        if (code == 409) {
                            t.done("Déjà présent");
                            conflicts.add(new File[] { f });
                            conflictDirs.add(dir);
                        } else {
                            t.done("Envoyé");
                            sent.incrementAndGet();
                        }
                    } catch (SessionException e) {
                        t.fail(e.getMessage());
                        throw e;
                    } catch (Exception e) {
                        t.fail(message(e));
                        failed.add(f.getName() + " : " + message(e));
                    }
                }
            } catch (SessionException e) {
                SwingUtilities.invokeLater(() -> handleError(e));
                return;
            }
            SwingUtilities.invokeLater(() -> {
                refresh();
                status(sent.get() + " fichier(s) envoyé(s)" + (failed.isEmpty() ? "" : " · " + failed.size() + " échec(s)"));
                if (!failed.isEmpty()) error("Certains fichiers n'ont pas été envoyés :\n" + String.join("\n", failed.subList(0, Math.min(15, failed.size()))));
                if (!conflicts.isEmpty()) {
                    int r = JOptionPane.showConfirmDialog(frame, conflicts.size() + " fichier(s) existent déjà sur le NAS. Les remplacer ?", "Fichiers existants",
                            JOptionPane.YES_NO_OPTION, JOptionPane.QUESTION_MESSAGE);
                    if (r == JOptionPane.YES_OPTION) {
                        for (int i = 0; i < conflicts.size(); i++) upload(Collections.singletonList(conflicts.get(i)[0]), conflictDirs.get(i), true);
                    }
                }
            });
        });
    }

    private void mkdir() {
        String name = JOptionPane.showInputDialog(frame, "Nom du nouveau dossier :", "Nouveau dossier", JOptionPane.PLAIN_MESSAGE);
        if (name == null || name.trim().isEmpty()) return;
        background(() -> api.mkdir(child(name.trim())), "Dossier créé");
    }

    private void renameSelection() {
        List<Item> sel = selection();
        if (sel.size() != 1) return;
        Item it = sel.get(0);
        Object v = JOptionPane.showInputDialog(frame, "Nouveau nom :", "Renommer", JOptionPane.PLAIN_MESSAGE, null, null, it.name);
        if (v == null) return;
        String to = v.toString().trim();
        if (to.isEmpty() || to.equals(it.name)) return;
        background(() -> api.rename(child(it.name), child(to)), "Renommé");
    }

    private void deleteSelection() {
        List<Item> sel = selection();
        if (sel.isEmpty()) return;
        String what = sel.size() == 1 ? "« " + sel.get(0).name + " »" + (sel.get(0).dir ? " et tout son contenu" : "") : sel.size() + " éléments";
        int r = JOptionPane.showConfirmDialog(frame, "Supprimer " + what + " du NAS ?\n(la corbeille du partage peut en garder une copie si elle est activée)",
                "Supprimer", JOptionPane.YES_NO_OPTION, JOptionPane.WARNING_MESSAGE);
        if (r != JOptionPane.YES_OPTION) return;
        background(() -> {
            for (Item it : sel) api.remove(child(it.name));
        }, "Supprimé");
    }

    /* ---------- Disques sur ce PC (partages SMB montés) ---------- */

    private volatile boolean mounting = false;
    private volatile List<DiskMounter.Result> disks = new ArrayList<>();

    private static java.util.prefs.Preferences prefs() {
        return java.util.prefs.Preferences.userNodeForPackage(PrivaNASApp.class);
    }

    /** Compte NAS (Samba) utilisé pour les disques : le compte connecté, ou celui choisi par l'admin. */
    private String smbUser() {
        if (conn == null) return null;
        if (!"admin".equals(conn.role)) return conn.user;
        String u = prefs().get("smbUser." + hostOf(conn), "");
        return u.isEmpty() ? null : u;
    }

    private static String hostOf(Conn c) {
        return URI.create(c.url).getHost();
    }

    /** Partages SMB accessibles, d'après la racine du NAS (bloquant, hors EDT). */
    private List<DiskMounter.Share> smbShares(String smbUser) throws IOException {
        List<DiskMounter.Share> out = new ArrayList<>();
        Set<String> seen = new HashSet<>();
        Object es = api.list("/").get("entries");
        if (es instanceof List) {
            for (Object o : (List<?>) es) {
                if (!(o instanceof Map)) continue;
                Item it = Item.of((Map<?, ?>) o);
                if (it.smbName == null) continue;
                String label = it.name.startsWith("~") ? "Mon dossier" : it.label();
                if (seen.add(it.smbName)) out.add(new DiskMounter.Share(it.smbName, label));
            }
        }
        // L'admin voit « Dossiers personnels » sans partage SMB : on ajoute le dossier du compte choisi.
        if (smbUser != null && seen.add(smbUser)) out.add(0, new DiskMounter.Share(smbUser, "Mon dossier"));
        return out;
    }

    /** Monte tous les partages en arrière-plan. Le tableau du mot de passe est effacé ensuite. */
    private void mountDisks(String smbUser, char[] pw) {
        if (conn == null || mounting) {
            Arrays.fill(pw, '\0');
            return;
        }
        mounting = true;
        updateActions();
        renderDisks("Montage des disques…");
        String host = hostOf(conn);
        new SwingWorker<List<DiskMounter.Result>, Void>() {
            @Override
            protected List<DiskMounter.Result> doInBackground() throws Exception {
                try {
                    List<DiskMounter.Share> shares = smbShares(smbUser);
                    if (shares.isEmpty()) return new ArrayList<>();
                    return DiskMounter.mountAll(host, smbUser, pw, shares);
                } finally {
                    Arrays.fill(pw, '\0');
                }
            }

            @Override
            protected void done() {
                mounting = false;
                try {
                    List<DiskMounter.Result> res = get();
                    disks = res;
                    long ok = res.stream().filter(r -> r.ok).count();
                    if (ok > 0 && "admin".equals(conn == null ? "" : conn.role)) prefs().put("smbUser." + host, smbUser);
                    renderDisks(null);
                    if (res.isEmpty()) {
                        status("Aucun partage réseau (SMB) à monter pour ce compte");
                    } else if (ok == res.size()) {
                        status(ok + " disque(s) monté(s) sur ce PC");
                    } else {
                        StringBuilder b = new StringBuilder();
                        for (DiskMounter.Result r : res) if (!r.ok) b.append("• ").append(r.share.label).append(" : ").append(r.error).append('\n');
                        status(ok + " disque(s) monté(s), " + (res.size() - ok) + " en échec");
                        error("Certains partages n'ont pas pu être montés comme disques :\n" + b);
                    }
                } catch (ExecutionException e) {
                    renderDisks(null);
                    if (e.getCause() instanceof SessionException) handleError(e.getCause());
                    else error("Montage des disques impossible : " + message(e.getCause()));
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                } finally {
                    updateActions();
                }
            }
        }.execute();
    }

    /** État des disques au démarrage (déjà montés ou non). */
    private void refreshDisks() {
        if (conn == null) return;
        String user = smbUser();
        if (user == null) {
            disks = new ArrayList<>();
            renderDisks(null);
            return;
        }
        String host = hostOf(conn);
        new SwingWorker<List<DiskMounter.Result>, Void>() {
            @Override
            protected List<DiskMounter.Result> doInBackground() throws Exception {
                return DiskMounter.mounted(host, smbShares(user));
            }

            @Override
            protected void done() {
                try {
                    if (!mounting) disks = get();
                } catch (Exception e) {
                    // NAS injoignable : la navigation affichera l'erreur
                }
                if (!mounting) renderDisks(null);
            }
        }.execute();
    }

    /** Demande le compte NAS (et son mot de passe) pour monter les disques. */
    private void promptMount(boolean afterLogin) {
        if (conn == null || mounting) return;
        boolean admin = "admin".equals(conn.role);
        JTextField u = new JTextField(admin ? str(smbUser(), "") : conn.user, 18);
        u.setEditable(admin);
        JPasswordField p = new JPasswordField(18);
        JPanel form = new JPanel(new GridLayout(0, 1, 0, 6));
        form.add(Theme.label(admin
                ? "<html>Le compte administrateur n'a pas d'accès réseau aux partages.<br>Indique un <b>utilisateur NAS</b> pour voir ses partages comme disques sur ce PC.</html>"
                : "<html>Mot de passe de <b>" + conn.user + "</b> pour monter tes partages comme disques sur ce PC.</html>", Theme.INK_SOFT, Font.PLAIN, 12.5f));
        form.add(fieldLabel("Utilisateur NAS"));
        form.add(u);
        form.add(fieldLabel("Mot de passe"));
        form.add(p);
        SwingUtilities.invokeLater(() -> (admin && u.getText().isEmpty() ? u : p).requestFocusInWindow());
        Object[] opts = { "Monter les disques", afterLogin ? "Plus tard" : "Annuler" };
        int r = JOptionPane.showOptionDialog(frame, form, "Disques sur ce PC", JOptionPane.OK_CANCEL_OPTION, JOptionPane.PLAIN_MESSAGE,
                new Theme.Glyph(Theme.Glyph.DRIVE, 32, Theme.ACCENT), opts, opts[0]);
        char[] pw = p.getPassword();
        p.setText("");
        String user = u.getText().trim();
        if (r != 0 || user.isEmpty() || pw.length == 0) {
            Arrays.fill(pw, '\0');
            return;
        }
        mountDisks(user, pw);
    }

    /** Remplit la zone « Disques sur ce PC » de la barre latérale. */
    private void renderDisks(String busy) {
        disksBox.removeAll();
        if (busy != null) {
            JLabel l = Theme.label(busy, Theme.INK_SOFT, Font.PLAIN, 12.5f);
            l.setIcon(Theme.dot(Theme.WARN, 9));
            l.setIconTextGap(8);
            l.setBorder(new EmptyBorder(6, 10, 6, 10));
            l.setAlignmentX(0);
            disksBox.add(l);
        } else {
            boolean any = false;
            for (DiskMounter.Result d : disks) {
                if (!d.ok) continue;
                any = true;
                String where = d.where == null ? "" : d.where.replaceAll("^.*[/\\\\](?=[^/\\\\]+$)", "");
                JButton b = Theme.button(where.isEmpty() ? d.share.label : where + "  " + d.share.label, new Theme.Glyph(Theme.Glyph.DRIVE, 16, Theme.OK), Theme.GHOST);
                b.setToolTipText("Ouvrir " + (d.where == null ? d.share.label : d.where) + " dans l'explorateur");
                b.addActionListener(e -> DiskMounter.open(d));
                diskRow(b);
            }
            if (!any) {
                JLabel l = Theme.label("Aucun disque monté", Theme.INK_FAINT, Font.PLAIN, 12.5f);
                l.setBorder(new EmptyBorder(4, 10, 6, 10));
                l.setAlignmentX(0);
                disksBox.add(l);
            }
            JButton m = Theme.small(Theme.button(any ? "Remonter les disques" : "Monter les disques", new Theme.Glyph(Theme.Glyph.PLUS, 14), any ? Theme.GHOST : Theme.SECONDARY));
            m.addActionListener(e -> promptMount(false));
            diskRow(m);
        }
        disksBox.revalidate();
        disksBox.repaint();
    }

    private void diskRow(JButton b) {
        b.setHorizontalAlignment(SwingConstants.LEFT);
        b.setAlignmentX(0);
        b.setMaximumSize(new Dimension(Integer.MAX_VALUE, b.getPreferredSize().height));
        disksBox.add(b);
        disksBox.add(Box.createVerticalStrut(2));
    }

    private void forget() {
        int r = JOptionPane.showConfirmDialog(frame, "Déconnecter cet ordinateur du NAS ?\nSon jeton d'accès sera révoqué et les disques du NAS retirés de ce PC.", "Déconnecter", JOptionPane.YES_NO_OPTION);
        if (r != JOptionPane.YES_OPTION) return;
        Conn c = conn;
        List<DiskMounter.Share> mountedShares = new ArrayList<>();
        for (DiskMounter.Result d : disks) mountedShares.add(d.share);
        disks = new ArrayList<>();
        renderDisks(null);
        new Thread(() -> {
            try {
                if (c != null && !mountedShares.isEmpty()) DiskMounter.unmountAll(hostOf(c), mountedShares);
            } catch (Exception ignored) {
                // déjà démontés
            }
            try {
                // API dédiée : l'appli repasse tout de suite à l'écran de connexion (api.use(null)).
                Api a = new Api();
                a.use(c);
                if (c != null) a.revoke();
            } catch (Exception ignored) {
                // NAS injoignable ou jeton déjà révoqué
            }
        }).start();
        if (c != null) prefs().remove("smbUser." + hostOf(c));
        Conn.delete();
        conn = null;
        api.use(null);
        model.set(new ArrayList<>());
        frame.setJMenuBar(null);
        cards.show(root, "login");
        urlField.setText(c == null ? "" : c.url);
        userField.setText(c == null ? "" : c.user);
        loginStatus.setText("Ordinateur déconnecté.");
        discover();
    }

    interface IoTask {
        void run() throws Exception;
    }

    private void background(IoTask task, String okMsg) {
        status("…");
        new SwingWorker<Void, Void>() {
            @Override
            protected Void doInBackground() throws Exception {
                task.run();
                return null;
            }

            @Override
            protected void done() {
                try {
                    get();
                    status(okMsg);
                    refresh();
                } catch (ExecutionException e) {
                    handleError(e.getCause());
                    refresh();
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        }.execute();
    }

    private void handleError(Throwable e) {
        if (e instanceof SessionException) {
            JOptionPane.showMessageDialog(frame, "Le NAS a refusé l'accès de cet ordinateur (jeton révoqué ?).\nReconnecte-toi.", "Accès refusé", JOptionPane.WARNING_MESSAGE);
            String url = conn == null ? "" : conn.url;
            String user = conn == null ? "" : conn.user;
            Conn.delete();
            conn = null;
            api.use(null);
            frame.setJMenuBar(null);
        cards.show(root, "login");
            urlField.setText(url);
            userField.setText(user);
            discover();
            return;
        }
        status(message(e));
        error(message(e));
    }

    private void status(String s) {
        statusLabel.setText(s);
    }

    private void error(String s) {
        JOptionPane.showMessageDialog(frame, s, "PrivaNAS", JOptionPane.ERROR_MESSAGE);
    }

    /* ---------- Barre de transferts ---------- */

    private static final AtomicInteger TRANSFER_SEQ = new AtomicInteger(1);

    final class Transfer {
        final int id = TRANSFER_SEQ.getAndIncrement();
        final JPanel row = new JPanel(new BorderLayout(10, 0));
        final JLabel label = new JLabel();
        final JProgressBar bar = new JProgressBar(0, 1000);
        long lastUi = 0;

        Transfer(String name) {
            SwingUtilities.invokeLater(() -> {
                row.setBorder(new EmptyBorder(3, 12, 3, 12));
                label.setText(name);
                label.setPreferredSize(new Dimension(320, 18));
                bar.setStringPainted(true);
                bar.setString("En attente…");
                row.add(label, BorderLayout.WEST);
                row.add(bar, BorderLayout.CENTER);
                transfersPanel.add(row);
                transfersPanel.revalidate();
            });
        }

        void progress(long done, long total) {
            long now = System.currentTimeMillis();
            if (now - lastUi < 120 && done != total) return;
            lastUi = now;
            SwingUtilities.invokeLater(() -> {
                if (total > 0) {
                    bar.setIndeterminate(false);
                    bar.setValue((int) (done * 1000 / total));
                    bar.setString(human(done) + " / " + human(total));
                } else {
                    bar.setIndeterminate(true);
                    bar.setString(human(done));
                }
            });
        }

        void done(String msg) {
            SwingUtilities.invokeLater(() -> {
                bar.setIndeterminate(false);
                bar.setValue(1000);
                bar.setString(msg.length() > 60 ? "Terminé" : msg);
            });
            removeLater();
        }

        void fail(String msg) {
            SwingUtilities.invokeLater(() -> {
                bar.setIndeterminate(false);
                bar.setForeground(new Color(0xd9, 0x3b, 0x3b));
                bar.setString("Erreur : " + msg);
            });
            removeLater();
        }

        private void removeLater() {
            javax.swing.Timer tm = new javax.swing.Timer(4000, e -> {
                transfersPanel.remove(row);
                transfersPanel.revalidate();
                transfersPanel.repaint();
            });
            tm.setRepeats(false);
            tm.start();
        }
    }

    /* ================================================================== */
    /* Modèle du tableau                                                   */
    /* ================================================================== */

    static final class Item {
        String name;
        String label;
        boolean dir;
        long size;
        long modified;
        boolean share;
        String smbName;

        static Item of(Map<?, ?> m) {
            Item i = new Item();
            i.name = str(m.get("name"), "");
            i.label = m.get("label") instanceof String ? (String) m.get("label") : null;
            i.dir = Boolean.TRUE.equals(m.get("dir"));
            i.size = num(m.get("size"));
            i.modified = num(m.get("modified"));
            i.share = Boolean.TRUE.equals(m.get("share"));
            Object smb = m.get("smb_name");
            boolean smbOn = !Boolean.FALSE.equals(m.get("smb"));
            i.smbName = smb instanceof String && smbOn ? (String) smb : null;
            return i;
        }

        String label() {
            return label != null ? label : name;
        }
    }

    static final class FileTableModel extends AbstractTableModel {
        private List<Item> items = new ArrayList<>();
        private final SimpleDateFormat fmt = new SimpleDateFormat("dd/MM/yyyy HH:mm");

        void set(List<Item> it) {
            items = it;
            fireTableDataChanged();
        }

        Item get(int r) {
            return items.get(r);
        }

        @Override
        public int getRowCount() {
            return items.size();
        }

        @Override
        public int getColumnCount() {
            return 3;
        }

        @Override
        public String getColumnName(int c) {
            return new String[] { "Nom", "Taille", "Modifié" }[c];
        }

        @Override
        public Class<?> getColumnClass(int c) {
            return c == 0 ? Item.class : String.class;
        }

        @Override
        public Object getValueAt(int r, int c) {
            Item i = items.get(r);
            switch (c) {
                case 0:
                    return i;
                case 1:
                    return i.dir ? "" : human(i.size);
                default:
                    return i.modified > 0 ? fmt.format(new Date(i.modified * 1000L)) : "";
            }
        }
    }

    /** Cellule de base du tableau : fond sombre, survol de ligne, sélection accent, marges. */
    static class RowRenderer extends DefaultTableCellRenderer {
        private static final long serialVersionUID = 1L;

        @Override
        public Component getTableCellRendererComponent(JTable t, Object v, boolean sel, boolean focus, int r, int c) {
            super.getTableCellRendererComponent(t, v, sel, false, r, c);
            boolean hover = Integer.valueOf(r).equals(t.getClientProperty("privanas.hoverRow"));
            setBackground(sel ? Theme.SELECTION : hover ? Theme.SURFACE_2 : Theme.SURFACE);
            setForeground(Theme.INK);
            setFont(Theme.font(Font.PLAIN, 13f));
            setIcon(null);
            setBorder(new EmptyBorder(0, 14, 0, 14));
            return this;
        }
    }

    static final class NameRenderer extends RowRenderer {
        private static final long serialVersionUID = 1L;

        @Override
        public Component getTableCellRendererComponent(JTable t, Object v, boolean sel, boolean focus, int r, int c) {
            Item i = (Item) v;
            super.getTableCellRendererComponent(t, i.label(), sel, focus, r, c);
            int g = i.share ? Theme.Glyph.SHARE : i.dir ? Theme.Glyph.FOLDER : Theme.Glyph.FILE;
            setIcon(new Theme.Glyph(g, 18, i.dir ? Theme.ACCENT : Theme.INK_SOFT));
            setIconTextGap(10);
            setFont(Theme.font(i.share ? Font.BOLD : Font.PLAIN, 13f));
            return this;
        }
    }

    static final class TextRenderer extends RowRenderer {
        private static final long serialVersionUID = 1L;
        private final int align;

        TextRenderer(int align) {
            this.align = align;
        }

        @Override
        public Component getTableCellRendererComponent(JTable t, Object v, boolean sel, boolean focus, int r, int c) {
            super.getTableCellRendererComponent(t, v, sel, focus, r, c);
            setHorizontalAlignment(align);
            setForeground(Theme.INK_SOFT);
            setFont(Theme.font(Font.PLAIN, 12.5f));
            return this;
        }
    }

    /** En-tête du tableau : petites capitales discrètes, filet en bas. */
    static final class HeaderRenderer extends DefaultTableCellRenderer {
        private static final long serialVersionUID = 1L;

        @Override
        public Component getTableCellRendererComponent(JTable t, Object v, boolean sel, boolean focus, int r, int c) {
            super.getTableCellRendererComponent(t, v == null ? "" : v.toString().toUpperCase(Locale.ROOT), false, false, r, c);
            setOpaque(true);
            setBackground(Theme.SURFACE);
            setForeground(Theme.INK_FAINT);
            setFont(Theme.font(Font.BOLD, 11f));
            setHorizontalAlignment(c == 1 ? SwingConstants.RIGHT : SwingConstants.LEFT);
            setBorder(BorderFactory.createCompoundBorder(BorderFactory.createMatteBorder(0, 0, 1, 0, Theme.LINE), new EmptyBorder(9, 14, 9, 14)));
            return this;
        }
    }

    /** Ligne de la liste des partages de la barre latérale. */
    static final class ShareRenderer extends JComponent implements ListCellRenderer<Item> {
        private static final long serialVersionUID = 1L;
        private transient Item value;
        private boolean selected;
        private boolean hover;

        @Override
        public Component getListCellRendererComponent(JList<? extends Item> list, Item v, int index, boolean sel, boolean focus) {
            value = v;
            selected = sel;
            hover = hovered(list, index);
            return this;
        }

        @Override
        protected void paintComponent(Graphics g) {
            if (value == null) return;
            Graphics2D g2 = (Graphics2D) g.create();
            g2.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
            g2.setRenderingHint(RenderingHints.KEY_TEXT_ANTIALIASING, RenderingHints.VALUE_TEXT_ANTIALIAS_ON);
            int w = getWidth(), h = getHeight();
            RoundRectangle2D.Float tile = new RoundRectangle2D.Float(1, 2, w - 2, h - 4, 10, 10);
            if (selected) {
                g2.setColor(Theme.ACCENT_SOFT);
                g2.fill(tile);
                g2.setColor(Theme.ACCENT);
                g2.fillRoundRect(1, 9, 3, h - 18, 3, 3);
            } else if (hover) {
                g2.setColor(Theme.SURFACE_2);
                g2.fill(tile);
            }
            int glyph = "/".equals(value.name) ? Theme.Glyph.SERVER : value.name.startsWith("~") ? Theme.Glyph.HOME : Theme.Glyph.SHARE;
            new Theme.Glyph(glyph, 16, selected ? Theme.ACCENT : Theme.INK_SOFT).paintIcon(this, g2, 12, (h - 16) / 2);
            g2.setFont(Theme.font(selected ? Font.BOLD : Font.PLAIN, 13f));
            g2.setColor(selected ? Theme.INK : Theme.INK_SOFT);
            FontMetrics fm = g2.getFontMetrics();
            String text = value.label();
            int max = w - 44;
            if (fm.stringWidth(text) > max) {
                while (text.length() > 1 && fm.stringWidth(text + "…") > max) text = text.substring(0, text.length() - 1);
                text += "…";
            }
            g2.drawString(text, 38, (h + fm.getAscent() - fm.getDescent()) / 2);
            g2.dispose();
        }
    }

    /** FlowLayout qui passe à la ligne et calcule sa hauteur en conséquence. */
    static final class WrapLayout extends FlowLayout {
        private static final long serialVersionUID = 1L;

        WrapLayout(int align, int hgap, int vgap) {
            super(align, hgap, vgap);
        }

        @Override
        public Dimension preferredLayoutSize(Container target) {
            return layoutSize(target, true);
        }

        @Override
        public Dimension minimumLayoutSize(Container target) {
            Dimension d = layoutSize(target, false);
            d.width -= getHgap() + 1;
            return d;
        }

        private Dimension layoutSize(Container target, boolean preferred) {
            synchronized (target.getTreeLock()) {
                Container sized = target;
                while (sized.getSize().width == 0 && sized.getParent() != null) sized = sized.getParent();
                int targetWidth = sized.getSize().width;
                if (targetWidth == 0) targetWidth = Integer.MAX_VALUE;
                Insets in = target.getInsets();
                int maxWidth = targetWidth - (in.left + in.right + getHgap() * 2);
                Dimension dim = new Dimension(0, 0);
                int rowW = 0, rowH = 0;
                for (Component m : target.getComponents()) {
                    if (!m.isVisible()) continue;
                    Dimension d = preferred ? m.getPreferredSize() : m.getMinimumSize();
                    if (rowW + d.width > maxWidth) {
                        dim.width = Math.max(dim.width, rowW);
                        dim.height += rowH + getVgap();
                        rowW = 0;
                        rowH = 0;
                    }
                    if (rowW != 0) rowW += getHgap();
                    rowW += d.width;
                    rowH = Math.max(rowH, d.height);
                }
                dim.width = Math.max(dim.width, rowW);
                dim.height += rowH;
                dim.width += in.left + in.right + getHgap() * 2;
                dim.height += in.top + in.bottom + getVgap() * 2;
                Container sp = SwingUtilities.getAncestorOfClass(JScrollPane.class, target);
                if (sp != null && target.isValid()) dim.width -= getHgap() + 1;
                return dim;
            }
        }
    }

    /* ================================================================== */
    /* Connexion enregistrée                                               */
    /* ================================================================== */

    static final class Conn {
        final String url, token, hostname, user, role;

        Conn(String url, String token, String hostname, String user, String role) {
            this.url = url;
            this.token = token;
            this.hostname = hostname;
            this.user = user;
            this.role = role;
        }

        static Path file() {
            String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
            String home = System.getProperty("user.home");
            Path base;
            if (os.contains("win") && System.getenv("APPDATA") != null) base = Paths.get(System.getenv("APPDATA"), "PrivaNAS");
            else if (os.contains("mac")) base = Paths.get(home, "Library", "Application Support", "PrivaNAS");
            else base = Paths.get(System.getenv().getOrDefault("XDG_CONFIG_HOME", home + "/.config"), "privanas");
            return base.resolve("connexion.properties");
        }

        void save() throws IOException {
            Path f = file();
            Files.createDirectories(f.getParent());
            Properties p = new Properties();
            p.setProperty("url", url);
            p.setProperty("token", token);
            p.setProperty("hostname", hostname);
            p.setProperty("user", user);
            p.setProperty("role", role);
            Path tmp = f.resolveSibling("connexion.properties.tmp");
            try (OutputStream o = Files.newOutputStream(tmp)) {
                p.store(o, "PrivaNAS - jeton de cet ordinateur (ne pas partager)");
            }
            restrict(tmp);
            Files.move(tmp, f, StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE);
        }

        /** Fichier lisible uniquement par le compte courant. */
        static void restrict(Path f) {
            try {
                Files.setPosixFilePermissions(f, PosixFilePermissions.fromString("rw-------"));
            } catch (UnsupportedOperationException | IOException e) {
                File x = f.toFile();
                x.setReadable(false, false);
                x.setWritable(false, false);
                x.setReadable(true, true);
                x.setWritable(true, true);
            }
        }

        static Conn load() {
            Path f = file();
            if (!Files.isRegularFile(f)) return null;
            Properties p = new Properties();
            try (InputStream in = Files.newInputStream(f)) {
                p.load(in);
            } catch (IOException e) {
                return null;
            }
            String url = p.getProperty("url", ""), token = p.getProperty("token", "");
            if (url.isEmpty() || token.isEmpty()) return null;
            return new Conn(url, token, p.getProperty("hostname", "PrivaNAS"), p.getProperty("user", ""), p.getProperty("role", "user"));
        }

        static void delete() {
            try {
                Files.deleteIfExists(file());
            } catch (IOException ignored) {
                // rien
            }
        }
    }

    static final class Found {
        final String url, hostname, version;

        Found(String url, String hostname, String version) {
            this.url = url;
            this.hostname = hostname;
            this.version = version;
        }

        @Override
        public String toString() {
            return hostname + "   —   " + url.replace("http://", "") + (version.isEmpty() ? "" : "   (v" + version + ")");
        }
    }

    /* ================================================================== */
    /* API du NAS                                                          */
    /* ================================================================== */

    static final class SessionException extends IOException {
        SessionException() {
            super("Accès refusé par le NAS");
        }
    }

    interface Progress {
        void update(long done, long total);
    }

    /** Client HTTP minimal sur HttpURLConnection (Java 7/8, sans java.net.http). */
    static final class Http {
        static final class Resp {
            int status;
            String body = "";
            long length = -1;
            InputStream stream;
            HttpURLConnection conn;
        }

        /**
         * Envoie une requête. body (texte JSON) ou upload (fichier local) ; streamOut = garder le flux de réponse ouvert.
         */
        static Resp call(String method, String url, Map<String, String> headers, String body, int connectMs, int readMs, Path upload, long uploadLen,
                Progress p) throws IOException {
            return call(method, url, headers, body, connectMs, readMs, upload, uploadLen, p, false);
        }

        static Resp call(String method, String url, Map<String, String> headers, String body, int connectMs, int readMs, Path upload, long uploadLen,
                Progress p, boolean streamOut) throws IOException {
            HttpURLConnection h = (HttpURLConnection) new URL(url).openConnection();
            h.setInstanceFollowRedirects(false);
            h.setConnectTimeout(connectMs);
            h.setReadTimeout(readMs);
            h.setUseCaches(false);
            h.setRequestMethod(method);
            if (headers != null) for (Map.Entry<String, String> e : headers.entrySet()) h.setRequestProperty(e.getKey(), e.getValue());
            if (body != null) {
                byte[] b = body.getBytes(StandardCharsets.UTF_8);
                h.setDoOutput(true);
                h.setFixedLengthStreamingMode(b.length);
                try (OutputStream os = h.getOutputStream()) {
                    os.write(b);
                }
            } else if (upload != null) {
                h.setDoOutput(true);
                h.setFixedLengthStreamingMode(uploadLen);
                byte[] buf = new byte[256 * 1024];
                try (InputStream in = new CountingInput(Files.newInputStream(upload), uploadLen, p); OutputStream os = h.getOutputStream()) {
                    int n;
                    while ((n = in.read(buf)) > 0) os.write(buf, 0, n);
                }
            }
            Resp r = new Resp();
            r.conn = h;
            r.status = h.getResponseCode();
            r.length = h.getContentLengthLong();
            InputStream in = r.status >= 400 ? h.getErrorStream() : h.getInputStream();
            if (streamOut) {
                r.stream = in;
                return r;
            }
            if (in != null) {
                try (InputStream i = in) {
                    r.body = new String(readAll(i), StandardCharsets.UTF_8);
                }
            }
            return r;
        }

        static byte[] readAll(InputStream in) throws IOException {
            ByteArrayOutputStream bo = new ByteArrayOutputStream();
            byte[] buf = new byte[16384];
            int n;
            while ((n = in.read(buf)) > 0) bo.write(buf, 0, n);
            return bo.toByteArray();
        }
    }

    static final class Api {
        private volatile Conn c;

        void use(Conn c) {
            this.c = c;
        }

        private Map<String, String> hdr(boolean json) {
            if (c == null) throw new IllegalStateException("Non connecté");
            Map<String, String> h = new LinkedHashMap<>();
            h.put("Authorization", "Bearer " + c.token);
            h.put("Accept", "application/json");
            if (json) h.put("Content-Type", "application/json");
            return h;
        }

        private static Map<?, ?> check(Http.Resp r) throws IOException {
            Object v = null;
            try {
                v = Json.parse(r.body);
            } catch (Exception ignored) {
                // corps non JSON
            }
            if (r.status == 401) throw new SessionException();
            if (r.status >= 400) {
                String msg = v instanceof Map && ((Map<?, ?>) v).get("error") instanceof String ? (String) ((Map<?, ?>) v).get("error") : "Erreur " + r.status;
                throw new IOException(msg);
            }
            return v instanceof Map ? (Map<?, ?>) v : new HashMap<>();
        }

        private Http.Resp send(String method, String pathAndQuery, String jsonBody, int readMs) throws IOException {
            Conn cc = c;
            if (cc == null) throw new IllegalStateException("Non connecté");
            try {
                return Http.call(method, cc.url + pathAndQuery, hdr(jsonBody != null), jsonBody, 6000, readMs, null, 0, null);
            } catch (ConnectException | SocketTimeoutException e) {
                throw new IOException("NAS injoignable (" + cc.url + ")");
            }
        }

        Map<?, ?> pair(String url, Map<String, Object> body) throws IOException {
            Map<String, String> h = new LinkedHashMap<>();
            h.put("Content-Type", "application/json");
            h.put("Accept", "application/json");
            Http.Resp r;
            try {
                r = Http.call("POST", url + "/api/devices/pair", h, Json.write(body), 6000, 15000, null, 0, null);
            } catch (IOException e) {
                throw new IOException("NAS injoignable à l'adresse " + url);
            }
            if (r.status == 401) throw new IOException("Identifiants invalides");
            return check(r);
        }

        void revoke() throws IOException {
            send("DELETE", "/api/devices/self", null, 4000);
        }

        Map<?, ?> list(String path) throws IOException {
            return check(send("GET", "/api/files?path=" + enc(path), null, 20000));
        }

        Set<String> fileNames(String dir) throws IOException {
            Set<String> out = new HashSet<>();
            Object es = list(dir).get("entries");
            if (es instanceof List) {
                for (Object o : (List<?>) es) {
                    if (o instanceof Map && !Boolean.TRUE.equals(((Map<?, ?>) o).get("dir"))) out.add(str(((Map<?, ?>) o).get("name"), ""));
                }
            }
            return out;
        }

        void mkdir(String path) throws IOException {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("path", path);
            check(send("POST", "/api/files/mkdir", Json.write(m), 30000));
        }

        void rename(String from, String to) throws IOException {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("from", from);
            m.put("to", to);
            check(send("POST", "/api/files/rename", Json.write(m), 30000));
        }

        void remove(String path) throws IOException {
            check(send("DELETE", "/api/files?path=" + enc(path), null, 120000));
        }

        void download(String path, Path dest, Progress p) throws IOException {
            Conn cc = c;
            if (cc == null) throw new IllegalStateException("Non connecté");
            Http.Resp r;
            try {
                r = Http.call("GET", cc.url + "/api/files/download?path=" + enc(path), hdr(false), null, 6000, 120000, null, 0, null, true);
            } catch (ConnectException e) {
                throw new IOException("NAS injoignable");
            }
            if (r.status >= 400) {
                String body = "";
                if (r.stream != null) {
                    try (InputStream in = r.stream) {
                        body = new String(Http.readAll(in), StandardCharsets.UTF_8);
                    }
                }
                if (r.status == 401) throw new SessionException();
                Object v = null;
                try {
                    v = Json.parse(body);
                } catch (Exception ignored) {
                    // rien
                }
                throw new IOException(v instanceof Map && ((Map<?, ?>) v).get("error") != null ? String.valueOf(((Map<?, ?>) v).get("error")) : "Téléchargement refusé (" + r.status + ")");
            }
            long total = r.length;
            long done = 0;
            byte[] buf = new byte[256 * 1024];
            try (InputStream in = r.stream; OutputStream out = Files.newOutputStream(dest)) {
                int n;
                while ((n = in.read(buf)) > 0) {
                    out.write(buf, 0, n);
                    done += n;
                    p.update(done, total);
                }
            }
            if (total > 0 && done != total) throw new IOException("Transfert incomplet");
            p.update(done, Math.max(total, done));
        }

        /** Renvoie le code HTTP (409 = déjà présent sans remplacement). */
        int upload(Path local, String remote, boolean overwrite, Progress p) throws IOException {
            Conn cc = c;
            if (cc == null) throw new IllegalStateException("Non connecté");
            long total = Files.size(local);
            Map<String, String> h = hdr(false);
            h.put("Content-Type", "application/octet-stream");
            Http.Resp r;
            try {
                r = Http.call("PUT", cc.url + "/api/files/upload?path=" + enc(remote) + (overwrite ? "&overwrite=true" : ""), h, null, 6000, 0, local, total, p);
            } catch (ConnectException e) {
                throw new IOException("NAS injoignable (" + cc.url + ")");
            }
            if (r.status == 409 && !overwrite) return 409;
            check(r);
            return r.status;
        }
    }

    static final class CountingInput extends FilterInputStream {
        private final long total;
        private final Progress p;
        private long done;

        CountingInput(InputStream in, long total, Progress p) {
            super(new BufferedInputStream(in, 256 * 1024));
            this.total = total;
            this.p = p;
        }

        @Override
        public int read(byte[] b, int off, int len) throws IOException {
            int n = super.read(b, off, len);
            if (n > 0) {
                done += n;
                p.update(done, total);
            }
            return n;
        }

        @Override
        public int read() throws IOException {
            int c = super.read();
            if (c >= 0) p.update(++done, total);
            return c;
        }
    }

    /* ================================================================== */
    /* JSON minimal (objets, tableaux, chaînes, nombres, booléens, null)   */
    /* ================================================================== */

    static final class Json {
        private final String s;
        private int i;

        private Json(String s) {
            this.s = s;
        }

        static Object parse(String s) {
            Json j = new Json(s);
            j.ws();
            Object v = j.value();
            j.ws();
            if (j.i != s.length()) throw new IllegalArgumentException("JSON : contenu en trop");
            return v;
        }

        private void ws() {
            while (i < s.length() && Character.isWhitespace(s.charAt(i))) i++;
        }

        private Object value() {
            if (i >= s.length()) throw new IllegalArgumentException("JSON : fin inattendue");
            char c = s.charAt(i);
            if (c == '{') return object();
            if (c == '[') return array();
            if (c == '"') return string();
            if (s.startsWith("true", i)) {
                i += 4;
                return Boolean.TRUE;
            }
            if (s.startsWith("false", i)) {
                i += 5;
                return Boolean.FALSE;
            }
            if (s.startsWith("null", i)) {
                i += 4;
                return null;
            }
            int st = i;
            while (i < s.length() && "+-0123456789.eE".indexOf(s.charAt(i)) >= 0) i++;
            if (st == i) throw new IllegalArgumentException("JSON : caractère inattendu");
            return Double.parseDouble(s.substring(st, i));
        }

        private Map<String, Object> object() {
            Map<String, Object> m = new LinkedHashMap<>();
            i++;
            ws();
            if (s.charAt(i) == '}') {
                i++;
                return m;
            }
            while (true) {
                ws();
                String k = string();
                ws();
                if (s.charAt(i++) != ':') throw new IllegalArgumentException("JSON : « : » attendu");
                ws();
                m.put(k, value());
                ws();
                char c = s.charAt(i++);
                if (c == '}') return m;
                if (c != ',') throw new IllegalArgumentException("JSON : « , » attendu");
            }
        }

        private List<Object> array() {
            List<Object> l = new ArrayList<>();
            i++;
            ws();
            if (s.charAt(i) == ']') {
                i++;
                return l;
            }
            while (true) {
                ws();
                l.add(value());
                ws();
                char c = s.charAt(i++);
                if (c == ']') return l;
                if (c != ',') throw new IllegalArgumentException("JSON : « , » attendu");
            }
        }

        private String string() {
            if (s.charAt(i) != '"') throw new IllegalArgumentException("JSON : chaîne attendue");
            i++;
            StringBuilder b = new StringBuilder();
            while (true) {
                char c = s.charAt(i++);
                if (c == '"') return b.toString();
                if (c != '\\') {
                    b.append(c);
                    continue;
                }
                char e = s.charAt(i++);
                switch (e) {
                    case 'n': b.append('\n'); break;
                    case 't': b.append('\t'); break;
                    case 'r': b.append('\r'); break;
                    case 'b': b.append('\b'); break;
                    case 'f': b.append('\f'); break;
                    case 'u':
                        b.append((char) Integer.parseInt(s.substring(i, i + 4), 16));
                        i += 4;
                        break;
                    default: b.append(e);
                }
            }
        }

        static String write(Object v) {
            if (v == null) return "null";
            if (v instanceof String) {
                StringBuilder b = new StringBuilder("\"");
                for (char c : ((String) v).toCharArray()) {
                    if (c == '"' || c == '\\') b.append('\\').append(c);
                    else if (c < 0x20) b.append(String.format("\\u%04x", (int) c));
                    else b.append(c);
                }
                return b.append('"').toString();
            }
            if (v instanceof Number || v instanceof Boolean) return v.toString();
            if (v instanceof Map) {
                StringJoiner j = new StringJoiner(",", "{", "}");
                for (Map.Entry<?, ?> e : ((Map<?, ?>) v).entrySet()) j.add(write(String.valueOf(e.getKey())) + ":" + write(e.getValue()));
                return j.toString();
            }
            if (v instanceof Collection) {
                StringJoiner j = new StringJoiner(",", "[", "]");
                for (Object o : (Collection<?>) v) j.add(write(o));
                return j.toString();
            }
            return write(v.toString());
        }
    }

    /* ================================================================== */
    /* Outils                                                              */
    /* ================================================================== */

    static String str(Object o, String def) {
        return o instanceof String ? (String) o : def;
    }

    static long num(Object o) {
        return o instanceof Number ? ((Number) o).longValue() : 0;
    }

    static String repeat(String s, int n) {
        StringBuilder b = new StringBuilder();
        for (int i = 0; i < n; i++) b.append(s);
        return b.toString();
    }

    static String enc(String s) {
        try { return URLEncoder.encode(s, "UTF-8").replace("+", "%20"); } catch (UnsupportedEncodingException e) { throw new RuntimeException(e); }
    }

    static String normalizeUrl(String u) {
        u = u.trim().replaceAll("/+$", "");
        if (u.isEmpty()) return u;
        return u.startsWith("http://") || u.startsWith("https://") ? u : "http://" + u;
    }

    static String human(long b) {
        if (b < 1024) return b + " o";
        String[] u = { "Kio", "Mio", "Gio", "Tio" };
        double v = b;
        int i = -1;
        while (v >= 1024 && i < u.length - 1) {
            v /= 1024;
            i++;
        }
        return String.format(Locale.FRANCE, "%.1f %s", v, u[i]);
    }

    static String message(Throwable e) {
        if (e == null) return "Erreur inconnue";
        if (e instanceof ExecutionException && e.getCause() != null) return message(e.getCause());
        String m = e.getMessage();
        return m == null || m.isEmpty() ? e.getClass().getSimpleName() : m;
    }

    static String platform() {
        String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
        return os.contains("win") ? "Windows" : os.contains("mac") ? "macOS" : "Linux";
    }

    static String computerName() {
        String n = System.getenv("COMPUTERNAME");
        if (n == null || n.isEmpty()) n = System.getenv("HOSTNAME");
        if (n == null || n.isEmpty()) {
            try {
                n = InetAddress.getLocalHost().getHostName();
            } catch (Exception e) {
                n = "Mon ordinateur";
            }
        }
        return n + " (Java)";
    }

    static Path downloadsDir() {
        Path d = Paths.get(System.getProperty("user.home"), "Downloads");
        if (!Files.isDirectory(d)) d = Paths.get(System.getProperty("user.home"));
        return d;
    }

    /** Nom de fichier utilisable localement (surtout sous Windows). */
    static String safeLocalName(String name) {
        StringBuilder b = new StringBuilder();
        for (char c : name.toCharArray()) b.append(Character.isISOControl(c) || "<>:\"/\\|?*".indexOf(c) >= 0 ? '_' : c);
        String s = b.toString();
        int kept = s.replaceAll("[. ]+$", "").length();
        if (kept < s.length()) s = s.substring(0, kept) + repeat("_", s.length() - kept);
        String stem = s.split("\\.", 2)[0].trim().toUpperCase(Locale.ROOT);
        if (stem.matches("CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]")) s = "_" + s;
        return s.isEmpty() ? "fichier" : s;
    }

    static final Set<String> EXEC_EXT = new HashSet<>(Arrays.asList("exe", "bat", "cmd", "com", "msi", "msp", "ps1", "psm1", "vbs", "vbe", "js", "jse", "wsf", "wsh", "hta",
            "lnk", "scr", "pif", "cpl", "reg", "jar", "app", "command", "sh", "url", "appref-ms"));

    static boolean isExecutable(String name) {
        String n = name.replaceAll("[. _]+$", "").toLowerCase(Locale.ROOT);
        int i = n.lastIndexOf('.');
        return i >= 0 && EXEC_EXT.contains(n.substring(i + 1));
    }

    static Path uniquePath(Path dir, String name) {
        Path p = dir.resolve(name);
        if (!Files.exists(p)) return p;
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name;
        String ext = dot > 0 ? name.substring(dot) : "";
        for (int n = 2;; n++) {
            p = dir.resolve(stem + " (" + n + ")" + ext);
            if (!Files.exists(p)) return p;
        }
    }

    static void openPath(Path p) {
        try {
            if (Desktop.isDesktopSupported() && Desktop.getDesktop().isSupported(Desktop.Action.OPEN)) {
                Desktop.getDesktop().open(p.toFile());
                return;
            }
            String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
            new ProcessBuilder(os.contains("mac") ? "open" : "xdg-open", p.toString()).start();
        } catch (Exception e) {
            JOptionPane.showMessageDialog(null, "Impossible d'ouvrir " + p + " : " + message(e));
        }
    }

    static void openUri(String u) {
        try {
            if (Desktop.isDesktopSupported() && Desktop.getDesktop().isSupported(Desktop.Action.BROWSE)) {
                Desktop.getDesktop().browse(URI.create(u));
                return;
            }
            String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
            new ProcessBuilder(os.contains("mac") ? "open" : os.contains("win") ? "explorer.exe" : "xdg-open", u).start();
        } catch (Exception e) {
            JOptionPane.showMessageDialog(null, "Impossible d'ouvrir " + u + " : " + message(e));
        }
    }

    /** Icône dessinée (cube PrivaHost), pas de fichier image à embarquer. */
    static Image appIcon(int size) {
        java.awt.image.BufferedImage img = new java.awt.image.BufferedImage(size, size, java.awt.image.BufferedImage.TYPE_INT_ARGB);
        Graphics2D g = img.createGraphics();
        g.setRenderingHint(RenderingHints.KEY_ANTIALIASING, RenderingHints.VALUE_ANTIALIAS_ON);
        g.setColor(ACCENT);
        g.fillRoundRect(0, 0, size, size, size / 4, size / 4);
        g.setColor(Color.WHITE);
        g.setStroke(new BasicStroke(Math.max(1.5f, size / 16f), BasicStroke.CAP_ROUND, BasicStroke.JOIN_ROUND));
        double s = size / 32.0;
        int[][] pts = { { 16, 6 }, { 7, 10 }, { 7, 22 }, { 16, 26 }, { 25, 22 }, { 25, 10 } };
        Polygon hex = new Polygon();
        for (int[] p : pts) hex.addPoint((int) (p[0] * s), (int) (p[1] * s));
        g.drawPolygon(hex);
        g.drawLine((int) (7 * s), (int) (10 * s), (int) (16 * s), (int) (14 * s));
        g.drawLine((int) (25 * s), (int) (10 * s), (int) (16 * s), (int) (14 * s));
        g.drawLine((int) (16 * s), (int) (14 * s), (int) (16 * s), (int) (26 * s));
        g.dispose();
        return img;
    }
}
