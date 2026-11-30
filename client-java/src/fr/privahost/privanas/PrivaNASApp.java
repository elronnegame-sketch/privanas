package fr.privahost.privanas;

import java.awt.*;
import java.awt.datatransfer.DataFlavor;
import java.awt.event.*;
import java.io.*;
import java.net.*;
import java.net.http.*;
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
import javax.swing.border.EmptyBorder;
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

    static final String VERSION = "1.0.0";
    static final Color ACCENT = new Color(0x1f, 0x6f, 0xeb);
    static final Color MUTED = new Color(0x66, 0x70, 0x85);

    public static void main(String[] args) {
        System.setProperty("apple.awt.application.name", "PrivaNAS");
        System.setProperty("apple.laf.useScreenMenuBar", "true");
        System.setProperty("awt.useSystemAAFontSettings", "on");
        SwingUtilities.invokeLater(() -> {
            try {
                UIManager.setLookAndFeel(UIManager.getSystemLookAndFeelClassName());
            } catch (Exception ignored) {
                // apparence par défaut
            }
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

    // Navigateur de fichiers
    private String cwd = "/";
    private boolean cwdWritable = false;
    private final Deque<String> history = new ArrayDeque<>();
    private final FileTableModel model = new FileTableModel();
    private final JTable table = new JTable(model);
    private final JLabel pathLabel = new JLabel("/");
    private final JLabel statusLabel = new JLabel(" ");
    private final JLabel nasLabel = new JLabel();
    private final JPanel transfersPanel = new JPanel();
    private final ExecutorService transfers = Executors.newFixedThreadPool(2, r -> {
        Thread t = new Thread(r, "transfert");
        t.setDaemon(true);
        return t;
    });

    private void start() {
        frame = new JFrame("PrivaNAS");
        frame.setDefaultCloseOperation(WindowConstants.EXIT_ON_CLOSE);
        frame.setIconImage(appIcon(64));
        frame.setMinimumSize(new Dimension(760, 520));
        frame.setSize(1000, 680);
        frame.setLocationRelativeTo(null);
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
        JPanel p = new JPanel(new GridBagLayout());
        p.setBorder(new EmptyBorder(24, 24, 24, 24));
        JPanel box = new JPanel();
        box.setLayout(new BoxLayout(box, BoxLayout.Y_AXIS));
        box.setPreferredSize(new Dimension(460, 520));

        JLabel title = new JLabel("PrivaNAS", new ImageIcon(appIcon(40)), SwingConstants.LEFT);
        title.setFont(title.getFont().deriveFont(Font.BOLD, 24f));
        title.setIconTextGap(12);
        JLabel sub = new JLabel("Connecte cet ordinateur à ton NAS");
        sub.setForeground(MUTED);

        JList<Found> list = new JList<>(foundModel);
        list.setVisibleRowCount(5);
        list.setSelectionMode(ListSelectionModel.SINGLE_SELECTION);
        list.addListSelectionListener(e -> {
            Found f = list.getSelectedValue();
            if (f != null) urlField.setText(f.url);
        });
        JScrollPane listScroll = new JScrollPane(list);
        listScroll.setPreferredSize(new Dimension(420, 110));

        JButton rescan = new JButton("Rechercher à nouveau");
        rescan.addActionListener(e -> discover());

        pairBtn = new JButton("Connecter");
        pairBtn.setFont(pairBtn.getFont().deriveFont(Font.BOLD));
        pairBtn.addActionListener(e -> pair());
        passField.addActionListener(e -> pair());

        JLabel powered = poweredLabel();

        for (JComponent c : new JComponent[] { title, sub }) c.setAlignmentX(0);
        box.add(title);
        box.add(Box.createVerticalStrut(4));
        box.add(sub);
        box.add(Box.createVerticalStrut(18));
        box.add(labeled("NAS trouvés sur le réseau", listScroll));
        JPanel scanRow = row(rescan);
        box.add(scanRow);
        box.add(Box.createVerticalStrut(10));
        box.add(labeled("Adresse du NAS", urlField));
        box.add(Box.createVerticalStrut(8));
        box.add(labeled("Utilisateur (compte NAS ou administrateur)", userField));
        box.add(Box.createVerticalStrut(8));
        box.add(labeled("Mot de passe", passField));
        box.add(Box.createVerticalStrut(12));
        box.add(row(pairBtn));
        loginStatus.setAlignmentX(0);
        loginStatus.setForeground(MUTED);
        box.add(loginStatus);
        box.add(Box.createVerticalGlue());
        powered.setAlignmentX(0);
        box.add(powered);
        p.add(box);
        return p;
    }

    private static JPanel labeled(String label, JComponent c) {
        JPanel p = new JPanel(new BorderLayout(0, 4));
        JLabel l = new JLabel(label);
        l.setForeground(MUTED);
        p.add(l, BorderLayout.NORTH);
        p.add(c, BorderLayout.CENTER);
        p.setAlignmentX(0);
        p.setMaximumSize(new Dimension(Integer.MAX_VALUE, p.getPreferredSize().height + (c instanceof JScrollPane ? 80 : 0)));
        return p;
    }

    private static JPanel row(JComponent... cs) {
        JPanel p = new JPanel(new FlowLayout(FlowLayout.LEFT, 0, 6));
        for (JComponent c : cs) p.add(c);
        p.setAlignmentX(0);
        p.setMaximumSize(new Dimension(Integer.MAX_VALUE, p.getPreferredSize().height));
        return p;
    }

    private static JLabel poweredLabel() {
        JLabel l = new JLabel("<html>Powered by <a href=''>PrivaHost</a> · v" + VERSION + "</html>");
        l.setForeground(MUTED);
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
        loginStatus.setText("Recherche des NAS sur le réseau local…");
        new SwingWorker<List<Found>, Found>() {
            @Override
            protected List<Found> doInBackground() throws Exception {
                String prefix = localPrefix();
                List<Found> out = new ArrayList<>();
                if (prefix == null) return out;
                HttpClient c = HttpClient.newBuilder().connectTimeout(Duration.ofMillis(700)).version(HttpClient.Version.HTTP_1_1).build();
                ExecutorService pool = Executors.newFixedThreadPool(48);
                List<Future<Found>> fs = new ArrayList<>();
                for (int i = 1; i <= 254; i++) {
                    String url = "http://" + prefix + i;
                    fs.add(pool.submit(() -> probe(c, url)));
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

    static Found probe(HttpClient c, String url) {
        try {
            HttpRequest rq = HttpRequest.newBuilder(URI.create(url + "/api/auth/status")).timeout(Duration.ofMillis(1500)).GET().build();
            HttpResponse<String> r = c.send(rq, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
            if (r.statusCode() != 200) return null;
            Object v = Json.parse(r.body());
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
            loginStatus.setText("Adresse, utilisateur et mot de passe sont obligatoires.");
            return;
        }
        pairBtn.setEnabled(false);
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
                Arrays.fill(pw, '\0');
                passField.setText("");
                pairBtn.setEnabled(true);
                try {
                    conn = get();
                    api.use(conn);
                    showBrowser();
                } catch (ExecutionException e) {
                    loginStatus.setText(message(e.getCause()));
                } catch (InterruptedException e) {
                    Thread.currentThread().interrupt();
                }
            }
        }.execute();
    }

    /* ================================================================== */
    /* Navigateur de fichiers                                              */
    /* ================================================================== */

    private Action backAct, homeAct, refreshAct, mkdirAct, uploadAct, downloadAct, openAct, renameAct, deleteAct, mountAct;

    private JComponent buildBrowser() {
        JPanel p = new JPanel(new BorderLayout());

        backAct = act("◀  Retour", "Dossier précédent", this::goBack);
        homeAct = act("⌂  Accueil", "Liste des partages", () -> navigate("/", true));
        refreshAct = act("⟳  Actualiser", "Recharger le dossier", this::refresh);
        mkdirAct = act("+  Nouveau dossier", "Créer un dossier ici", this::mkdir);
        uploadAct = act("⬆  Envoyer", "Envoyer des fichiers ou dossiers dans ce dossier", this::chooseUpload);
        downloadAct = act("⬇  Télécharger", "Télécharger la sélection dans Téléchargements", this::downloadSelection);
        openAct = act("Ouvrir", "Ouvrir avec l'application par défaut", this::openSelection);
        renameAct = act("Renommer", "Renommer l'élément sélectionné", this::renameSelection);
        deleteAct = act("Supprimer", "Supprimer la sélection", this::deleteSelection);
        mountAct = act("Monter le partage", "Ouvrir le partage dans l'explorateur (SMB)", this::mountShare);

        JToolBar tb = new JToolBar();
        tb.setFloatable(false);
        tb.setBorder(new EmptyBorder(6, 8, 6, 8));
        for (Action a : new Action[] { backAct, homeAct, refreshAct }) tb.add(a);
        tb.addSeparator();
        for (Action a : new Action[] { mkdirAct, uploadAct, downloadAct, openAct, renameAct, deleteAct }) tb.add(a);
        tb.addSeparator();
        tb.add(mountAct);

        JPanel top = new JPanel(new BorderLayout());
        top.add(tb, BorderLayout.NORTH);
        JPanel pathBar = new JPanel(new BorderLayout());
        pathBar.setBorder(new EmptyBorder(4, 12, 6, 12));
        pathLabel.setFont(pathLabel.getFont().deriveFont(Font.BOLD, 14f));
        nasLabel.setForeground(MUTED);
        pathBar.add(pathLabel, BorderLayout.WEST);
        pathBar.add(nasLabel, BorderLayout.EAST);
        top.add(pathBar, BorderLayout.SOUTH);
        p.add(top, BorderLayout.NORTH);

        table.setRowHeight(26);
        table.setShowVerticalLines(false);
        table.setAutoCreateRowSorter(true);
        table.setFillsViewportHeight(true);
        table.getColumnModel().getColumn(0).setPreferredWidth(460);
        table.getColumnModel().getColumn(1).setPreferredWidth(110);
        table.getColumnModel().getColumn(2).setPreferredWidth(170);
        table.getColumnModel().getColumn(0).setCellRenderer(new NameRenderer());
        DefaultTableCellRenderer right = new DefaultTableCellRenderer();
        right.setHorizontalAlignment(SwingConstants.RIGHT);
        table.getColumnModel().getColumn(1).setCellRenderer(right);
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
        JScrollPane sp = new JScrollPane(table);
        sp.setTransferHandler(dnd);
        p.add(sp, BorderLayout.CENTER);

        JPanel bottom = new JPanel(new BorderLayout());
        transfersPanel.setLayout(new BoxLayout(transfersPanel, BoxLayout.Y_AXIS));
        bottom.add(transfersPanel, BorderLayout.NORTH);
        JPanel status = new JPanel(new BorderLayout());
        status.setBorder(new EmptyBorder(4, 12, 6, 12));
        statusLabel.setForeground(MUTED);
        status.add(statusLabel, BorderLayout.WEST);
        status.add(poweredLabel(), BorderLayout.EAST);
        bottom.add(status, BorderLayout.SOUTH);
        p.add(bottom, BorderLayout.SOUTH);
        return p;
    }

    private static Action act(String name, String tip, Runnable r) {
        Action a = new AbstractAction(name) {
            @Override
            public void actionPerformed(ActionEvent e) {
                if (isEnabled()) r.run();
            }
        };
        a.putValue(Action.SHORT_DESCRIPTION, tip);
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
        nasLabel.setText(conn.hostname + " · " + conn.user + ("admin".equals(conn.role) ? " (administrateur)" : "") + " · " + conn.url);
        frame.setTitle("PrivaNAS — " + conn.hostname);
        cards.show(root, "browser");
        history.clear();
        navigate("/", false);
    }

    private void navigate(String path, boolean remember) {
        if (remember && !path.equals(cwd)) history.push(cwd);
        String target = path;
        status("Chargement…");
        new SwingWorker<Map<?, ?>, Void>() {
            @Override
            protected Map<?, ?> doInBackground() throws Exception {
                return api.list(target);
            }

            @Override
            protected void done() {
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
                    pathLabel.setText("/".equals(cwd) ? "Partages" : displayPath(cwd));
                    long files = items.stream().filter(i -> !i.dir).count();
                    status(items.size() + " élément(s)" + (files > 0 ? " · " + files + " fichier(s)" : "") + (cwdWritable || "/".equals(cwd) ? "" : " · lecture seule"));
                    updateActions();
                } catch (ExecutionException e) {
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
        mountAct.setEnabled(shareForMount() != null);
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

    /** Partage SMB correspondant au dossier courant ou à la sélection (à la racine). */
    private Item shareForMount() {
        if ("/".equals(cwd)) {
            List<Item> sel = selection();
            if (sel.size() == 1 && sel.get(0).smbName != null) return sel.get(0);
            return null;
        }
        String first = cwd.substring(1).split("/")[0];
        Item fake = new Item();
        fake.name = first;
        fake.smbName = first.startsWith("~") ? ("~homes".equals(first) ? null : conn.user) : first;
        return fake.smbName == null ? null : fake;
    }

    private void mountShare() {
        Item share = shareForMount();
        if (share == null) return;
        String host = URI.create(conn.url).getHost();
        String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
        try {
            if (os.contains("win")) {
                // L'Explorateur demande lui-même les identifiants : aucun mot de passe sur une ligne de commande.
                new ProcessBuilder("explorer.exe", "\\\\" + host + "\\" + share.smbName).start();
                status("Ouverture de \\\\" + host + "\\" + share.smbName + " (clic droit → Connecter un lecteur réseau pour une lettre fixe)");
            } else {
                String url = "smb://" + enc(conn.user) + "@" + host + "/" + enc(share.smbName);
                if (os.contains("mac")) {
                    new ProcessBuilder("open", url).start();
                } else {
                    openUri(url);
                }
                status("Ouverture de " + url);
            }
        } catch (Exception e) {
            error("Impossible d'ouvrir le partage : " + message(e));
        }
    }

    private void forget() {
        int r = JOptionPane.showConfirmDialog(frame, "Déconnecter cet ordinateur du NAS ?\nSon jeton d'accès sera révoqué.", "Déconnecter", JOptionPane.YES_NO_OPTION);
        if (r != JOptionPane.YES_OPTION) return;
        Conn c = conn;
        new Thread(() -> {
            try {
                api.revoke();
            } catch (Exception ignored) {
                // NAS injoignable ou jeton déjà révoqué
            }
        }).start();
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

    static final class NameRenderer extends DefaultTableCellRenderer {
        @Override
        public Component getTableCellRendererComponent(JTable t, Object v, boolean sel, boolean focus, int r, int c) {
            Item i = (Item) v;
            super.getTableCellRendererComponent(t, i.label(), sel, focus, r, c);
            setIcon(UIManager.getIcon(i.dir ? "FileView.directoryIcon" : "FileView.fileIcon"));
            setIconTextGap(8);
            setFont(getFont().deriveFont(i.share ? Font.BOLD : Font.PLAIN));
            return this;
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

    static final class Api {
        private final HttpClient http = HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(6)).version(HttpClient.Version.HTTP_1_1)
                .followRedirects(HttpClient.Redirect.NEVER).build();
        private volatile Conn c;

        void use(Conn c) {
            this.c = c;
        }

        private HttpRequest.Builder rq(String pathAndQuery) {
            if (c == null) throw new IllegalStateException("Non connecté");
            return HttpRequest.newBuilder(URI.create(c.url + pathAndQuery)).header("Authorization", "Bearer " + c.token).header("Accept", "application/json");
        }

        private static Map<?, ?> check(HttpResponse<String> r) throws IOException {
            Object v = null;
            try {
                v = Json.parse(r.body());
            } catch (Exception ignored) {
                // corps non JSON
            }
            if (r.statusCode() == 401) throw new SessionException();
            if (r.statusCode() >= 400) {
                String msg = v instanceof Map && ((Map<?, ?>) v).get("error") instanceof String ? (String) ((Map<?, ?>) v).get("error") : "Erreur " + r.statusCode();
                throw new IOException(msg);
            }
            return v instanceof Map ? (Map<?, ?>) v : new HashMap<>();
        }

        private HttpResponse<String> send(HttpRequest req) throws IOException {
            try {
                return http.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new IOException("Interrompu");
            } catch (ConnectException | HttpConnectTimeoutException e) {
                throw new IOException("NAS injoignable (" + (c == null ? "" : c.url) + ")");
            }
        }

        Map<?, ?> pair(String url, Map<String, Object> body) throws IOException {
            HttpRequest req = HttpRequest.newBuilder(URI.create(url + "/api/devices/pair")).timeout(Duration.ofSeconds(15)).header("Content-Type", "application/json")
                    .POST(HttpRequest.BodyPublishers.ofString(Json.write(body), StandardCharsets.UTF_8)).build();
            HttpResponse<String> r;
            try {
                r = http.send(req, HttpResponse.BodyHandlers.ofString(StandardCharsets.UTF_8));
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new IOException("Interrompu");
            } catch (IOException e) {
                throw new IOException("NAS injoignable à l'adresse " + url);
            }
            if (r.statusCode() == 401) throw new IOException("Identifiants invalides");
            return check(r);
        }

        void revoke() throws IOException {
            send(rq("/api/devices/self").timeout(Duration.ofSeconds(4)).DELETE().build());
        }

        Map<?, ?> list(String path) throws IOException {
            return check(send(rq("/api/files?path=" + enc(path)).timeout(Duration.ofSeconds(20)).GET().build()));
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
            check(send(rq("/api/files/mkdir").header("Content-Type", "application/json").POST(HttpRequest.BodyPublishers.ofString(Json.write(Map.of("path", path)), StandardCharsets.UTF_8)).build()));
        }

        void rename(String from, String to) throws IOException {
            check(send(rq("/api/files/rename").header("Content-Type", "application/json")
                    .POST(HttpRequest.BodyPublishers.ofString(Json.write(Map.of("from", from, "to", to)), StandardCharsets.UTF_8)).build()));
        }

        void remove(String path) throws IOException {
            check(send(rq("/api/files?path=" + enc(path)).DELETE().build()));
        }

        void download(String path, Path dest, Progress p) throws IOException {
            HttpResponse<InputStream> r;
            try {
                r = http.send(rq("/api/files/download?path=" + enc(path)).GET().build(), HttpResponse.BodyHandlers.ofInputStream());
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
                throw new IOException("Interrompu");
            } catch (ConnectException e) {
                throw new IOException("NAS injoignable");
            }
            if (r.statusCode() >= 400) {
                String body;
                try (InputStream in = r.body()) {
                    body = new String(in.readAllBytes(), StandardCharsets.UTF_8);
                }
                if (r.statusCode() == 401) throw new SessionException();
                Object v = null;
                try {
                    v = Json.parse(body);
                } catch (Exception ignored) {
                    // rien
                }
                throw new IOException(v instanceof Map && ((Map<?, ?>) v).get("error") != null ? String.valueOf(((Map<?, ?>) v).get("error")) : "Téléchargement refusé (" + r.statusCode() + ")");
            }
            long total = r.headers().firstValueAsLong("content-length").orElse(-1);
            long done = 0;
            byte[] buf = new byte[256 * 1024];
            try (InputStream in = r.body(); OutputStream out = Files.newOutputStream(dest)) {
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
            long total = Files.size(local);
            HttpRequest.BodyPublisher pub = HttpRequest.BodyPublishers.fromPublisher(HttpRequest.BodyPublishers.ofInputStream(() -> {
                try {
                    return new CountingInput(Files.newInputStream(local), total, p);
                } catch (IOException e) {
                    throw new UncheckedIOException(e);
                }
            }), total);
            HttpRequest req = rq("/api/files/upload?path=" + enc(remote) + (overwrite ? "&overwrite=true" : "")).header("Content-Type", "application/octet-stream").PUT(pub).build();
            HttpResponse<String> r = send(req);
            if (r.statusCode() == 409 && !overwrite) return 409;
            check(r);
            return r.statusCode();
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

    static String enc(String s) {
        return URLEncoder.encode(s, StandardCharsets.UTF_8).replace("+", "%20");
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
        if (kept < s.length()) s = s.substring(0, kept) + "_".repeat(s.length() - kept);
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
