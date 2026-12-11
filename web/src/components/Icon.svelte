<script lang="ts" module>
  // Every icon comes from Lucide (https://lucide.dev). Do not draw icons by hand: pick a Lucide icon and map it here.
  import Activity from '@lucide/svelte/icons/activity';
  import ArrowLeftRight from '@lucide/svelte/icons/arrow-left-right';
  import ArrowUp from '@lucide/svelte/icons/arrow-up';
  import Bolt from '@lucide/svelte/icons/bolt';
  import ChartColumn from '@lucide/svelte/icons/chart-column';
  import Check from '@lucide/svelte/icons/check';
  import ChevronDown from '@lucide/svelte/icons/chevron-down';
  import ChevronLeft from '@lucide/svelte/icons/chevron-left';
  import ChevronRight from '@lucide/svelte/icons/chevron-right';
  import CircleLetterC from '@lucide/svelte/icons/circle-letter-c';
  import Clock from '@lucide/svelte/icons/clock';
  import Crown from '@lucide/svelte/icons/crown';
  import Ellipsis from '@lucide/svelte/icons/ellipsis';
  import FileText from '@lucide/svelte/icons/file-text';
  import Files from '@lucide/svelte/icons/files';
  import Flag from '@lucide/svelte/icons/flag';
  import Flame from '@lucide/svelte/icons/flame';
  import HeartCrack from '@lucide/svelte/icons/heart-crack';
  import Info from '@lucide/svelte/icons/info';
  import LayoutGrid from '@lucide/svelte/icons/layout-grid';
  import Link from '@lucide/svelte/icons/link';
  import List from '@lucide/svelte/icons/list';
  import Lock from '@lucide/svelte/icons/lock';
  import LogOut from '@lucide/svelte/icons/log-out';
  import Moon from '@lucide/svelte/icons/moon';
  import Pencil from '@lucide/svelte/icons/pencil';
  import Plus from '@lucide/svelte/icons/plus';
  import Printer from '@lucide/svelte/icons/printer';
  import Radio from '@lucide/svelte/icons/radio';
  import RotateCcw from '@lucide/svelte/icons/rotate-ccw';
  import RotateCw from '@lucide/svelte/icons/rotate-cw';
  import Rows2 from '@lucide/svelte/icons/rows-2';
  import Search from '@lucide/svelte/icons/search';
  import Send from '@lucide/svelte/icons/send';
  import Settings from '@lucide/svelte/icons/settings';
  import Shield from '@lucide/svelte/icons/shield';
  import Sparkles from '@lucide/svelte/icons/sparkles';
  import SquareLetterT from '@lucide/svelte/icons/square-letter-t';
  import Sun from '@lucide/svelte/icons/sun';
  import Swords from '@lucide/svelte/icons/swords';
  import TableTennis from '@lucide/svelte/icons/table-tennis';
  import Target from '@lucide/svelte/icons/target';
  import Timer from '@lucide/svelte/icons/timer';
  import Trash from '@lucide/svelte/icons/trash';
  import TrendingUp from '@lucide/svelte/icons/trending-up';
  import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
  import Play from '@lucide/svelte/icons/play';
  import Trophy from '@lucide/svelte/icons/trophy';
  import Unlink from '@lucide/svelte/icons/unlink';
  import Upload from '@lucide/svelte/icons/upload';
  import User from '@lucide/svelte/icons/user';
  import Users from '@lucide/svelte/icons/users';
  import X from '@lucide/svelte/icons/x';
  import Zap from '@lucide/svelte/icons/zap';

  // App name -> Lucide icon.
  const ICONS = {
    match: TableTennis,
    night: List,
    lineup: Users,
    sun: Sun,
    moon: Moon,
    more: Ellipsis,
    plus: Plus,
    close: X,
    chevron: ChevronRight,
    down: ChevronDown,
    left: ChevronLeft,
    right: ChevronRight,
    print: Printer,
    sheet: FileText,
    slips: Files,
    upload: Upload,
    check: Check,
    settings: Settings,
    user: User,
    logout: LogOut,
    info: Info,
    board: Radio,
    send: Send,
    warn: TriangleAlert,
    play: Play,
    share: Link,
    unlink: Unlink,
    refresh: RotateCw,
    lock: Lock,
    captain: CircleLetterC,
    timer: Timer,
    'timeout-used': SquareLetterT,
    stats: ChartColumn,
    edit: Pencil,
    trash: Trash,
    rows: Rows2,
    columns: LayoutGrid,
    trophy: Trophy,
    up: ArrowUp,
    swap: ArrowLeftRight,
    club: Flag,
    search: Search,
    activity: Activity,
    bolt: Bolt,
    clock: Clock,
    crown: Crown,
    flame: Flame,
    'heart-crack': HeartCrack,
    'rotate-ccw': RotateCcw,
    shield: Shield,
    sparkles: Sparkles,
    swords: Swords,
    target: Target,
    'trending-up': TrendingUp,
    zap: Zap,
  } as const;

  export type IconName = keyof typeof ICONS;
</script>

<script lang="ts">
  let { name, size = 20 }: { name: IconName; size?: number } = $props();
  const Glyph = $derived(ICONS[name]);
</script>

<Glyph {size} class="icon-{name}" aria-hidden="true" />
