#!/usr/bin/env node
// Dọn bản dựng Cargo thừa trong một thư mục target.
// Tệp này dùng chung cho nhiều dự án: bản ở đây có thể là bản chép, muốn đổi thì đổi bản gốc rồi chép lại nguyên văn.
//
// Xóa theo thứ tự:
//   1. gói của kho: mỗi đích chỉ giữ đợt dựng mới nhất (đổi số phiên bản, thư viện hay cấu hình là Cargo dựng bộ mới, để nguyên bộ cũ);
//   2. thư viện ngoài: bản không dùng quá N ngày so với lần dựng gần nhất (mặc định 3);
//   3. còn quá mức trần (mặc định 10 GB) thì xóa tiếp, bản lâu không dùng nhất trước, chừa lại lượt dựng gần nhất.
// Không đụng bộ cài trong bundle, tệp chạy ở gốc hồ sơ dựng và thư mục lạ. Đang có lượt dựng thì bỏ qua.
//
// Dùng: node don-target.cjs [thư mục target] [--days N] [--max-gb N] [--moi-gio N] [--dry-run]
//   --moi-gio N   đã dọn trong N giờ qua thì thoát ngay
'use strict';

const fs = require('fs');
const path = require('path');
const { execFileSync } = require('child_process');

const GIO = 36e5;
// NTFS ghi giờ đọc trễ tới một giờ, nên hai bản dùng cách nhau dưới hai giờ coi như cùng một đợt.
const CUNG_DOT = 2 * GIO;
const LUOT_GAN_NHAT = 4 * GIO;
const DAU_LAN_TRUOC = '.don-target.log';

const args = process.argv.slice(2);
const CO_SO = ['--days', '--max-gb', '--moi-gio'];
const thuXem = args.includes('--dry-run');

function thoat(ma, cau) {
  if (cau) console.log(cau);
  process.exit(ma);
}

function so(ten, macDinh) {
  const i = args.indexOf(ten);
  if (i < 0) return macDinh;
  const n = Number(args[i + 1]);
  if (args[i + 1] === undefined || !Number.isFinite(n) || n < 0) thoat(1, `Tham số ${ten} không hợp lệ: không xóa gì`);
  return n;
}
const soNgay = so('--days', 3);
const tran = so('--max-gb', 10) * 2 ** 30;
const moiGio = so('--moi-gio', 0);
const thuMuc = args.find((a, i) => !a.startsWith('--') && !CO_SO.includes(args[i - 1]));
const target = path.resolve(thuMuc || 'target');

const doc = (p) => {
  try {
    return fs.readdirSync(p, { withFileTypes: true });
  } catch {
    return [];
  }
};
const thuMucCon = (p) => doc(p).filter((e) => e.isDirectory()).map((e) => path.join(p, e.name));
const gioSua = (p) => {
  try {
    return fs.statSync(p).mtimeMs;
  } catch {
    return 0;
  }
};

function coGioDoc() {
  if (process.platform !== 'win32') return true;
  try {
    const ra = execFileSync('fsutil', ['behavior', 'query', 'disablelastaccess'], { encoding: 'utf8' });
    const m = ra.match(/=\s*(\d+)/);
    return m ? Number(m[1]) % 2 === 0 : false;
  } catch {
    return false;
  }
}

// Chỉ hỏi thông tin tệp, không đọc nội dung: đọc là làm mới giờ đọc, mất căn cứ để dọn.
function duyet(p, f) {
  for (const e of doc(p)) {
    const q = path.join(p, e.name);
    if (e.isDirectory()) duyet(q, f);
    else {
      try {
        f(q, fs.statSync(q));
      } catch {}
    }
  }
}

function co(p) {
  let t = 0;
  duyet(p, (_q, s) => {
    t += s.size;
  });
  return t;
}

function lanDungCuoi(dir, boJson) {
  let t = 0;
  duyet(dir, (q, s) => {
    if (!(boJson && q.endsWith('.json'))) t = Math.max(t, s.atimeMs, s.mtimeMs);
  });
  return t || gioSua(dir);
}

// Cargo mở các tệp khóa này suốt lượt dựng. Trên Windows, mở kiểu không chia sẻ sẽ hỏng khi có nơi khác đang mở.
function dangDung(hoSo) {
  if (process.platform !== 'win32') return false;
  const KHONG_CHIA_SE = 0x10000000; // UV_FS_O_EXLOCK của libuv
  return ['.cargo-lock', '.cargo-build-lock', '.cargo-artifact-lock'].some((ten) => {
    const p = path.join(hoSo, ten);
    if (!fs.existsSync(p)) return false;
    try {
      fs.closeSync(fs.openSync(p, fs.constants.O_RDWR | KHONG_CHIA_SE));
      return false;
    } catch {
      return true;
    }
  });
}

// Tên các gói của kho đang nằm cạnh thư mục target. Không hỏi được thì coi như không có, chỉ còn luật số ngày và mức trần.
function goiCuaKho() {
  try {
    const ra = execFileSync('cargo', ['metadata', '--no-deps', '--offline', '--format-version', '1'], {
      cwd: path.dirname(target),
      encoding: 'utf8',
      maxBuffer: 64 * 2 ** 20,
      stdio: ['ignore', 'pipe', 'ignore'],
    });
    return new Set(JSON.parse(ra).packages.map((p) => p.name));
  } catch {
    return new Set();
  }
}

// Đích của một bản dựng, ví dụ "test-lib-abc". Bản chỉ kiểm mã (clippy, check) tách riêng với bản dựng đủ.
function dichCua(banDung) {
  const ten = (p) => doc(p).map((e) => e.name);
  const dich = ten(path.join(banDung, 'fingerprint')).find((n) => !/^(dep-|output-|invoked)/.test(n) && !n.endsWith('.json'));
  if (!dich) return null;
  const ra = ten(path.join(banDung, 'out'));
  const chiKiem = ra.some((n) => n.endsWith('.rmeta')) && !ra.some((n) => /\.(rlib|exe|dll|lib)$/.test(n));
  return `${dich}|${chiKiem ? 'kiem' : 'du'}`;
}

const kq = { xoa: 0, byte: 0, loi: 0 };
function xoa(p, byte) {
  if (!thuXem) {
    try {
      fs.rmSync(p, { recursive: true, force: true, maxRetries: 2 });
    } catch {
      kq.loi++;
      return false;
    }
  }
  kq.xoa++;
  kq.byte += byte;
  return true;
}

if (!fs.existsSync(target)) thoat(0);
if (!fs.existsSync(path.join(target, 'CACHEDIR.TAG')) && !fs.existsSync(path.join(target, '.rustc_info.json')))
  thoat(1, `${target} không phải thư mục dựng của Cargo: không xóa gì`);
const nhatKy = path.join(target, DAU_LAN_TRUOC);
if (moiGio && Date.now() - gioSua(nhatKy) < moiGio * GIO) thoat(0);
if (!coGioDoc()) thoat(1, 'Ổ tắt ghi giờ đọc tệp: không xóa gì');

const laHoSo = (d) => fs.existsSync(path.join(d, 'build')) || fs.existsSync(path.join(d, 'incremental'));
// target/<hồ sơ> hoặc target/<nền tảng>/<hồ sơ>
const hoSo = thuMucCon(target).flatMap((d) => (laHoSo(d) ? [d] : thuMucCon(d).filter(laHoSo)));
if (hoSo.some(dangDung)) thoat(0, 'Đang có lượt dựng dùng thư mục này: để lần sau dọn');

const cuaKho = goiCuaKho();
// Đổi số phiên bản hay cấu hình là Cargo dựng cả bộ mới: bản dùng từ trước đó hết hạn, miễn là đích đó đã có bản mới hơn.
const suaCauHinh = gioSua(path.join(path.dirname(target), 'Cargo.toml'));
const conLai = [];

function giuDotMoiNhat(ds) {
  ds.sort((a, b) => b.t - a.t);
  ds.forEach((x, i) => {
    const daThay = x.t < suaCauHinh && ds[0].t >= suaCauHinh;
    if (i > 0 && (daThay || ds[0].t - x.t > CUNG_DOT)) xoa(x.d, co(x.d));
    else conLai.push({ ...x, giu: i === 0 });
  });
}

const ngoai = [];
for (const h of hoSo) {
  for (const goi of thuMucCon(path.join(h, 'build'))) {
    const nhom = new Map();
    for (const d of thuMucCon(goi)) {
      const x = { d, t: lanDungCuoi(path.join(d, 'fingerprint'), true) };
      if (!cuaKho.has(path.basename(goi))) {
        ngoai.push(x);
        continue;
      }
      const k = dichCua(d) || d;
      nhom.set(k, [...(nhom.get(k) || []), x]);
    }
    for (const ds of nhom.values()) giuDotMoiNhat(ds);
  }
  const nhom = new Map();
  for (const d of thuMucCon(path.join(h, 'incremental'))) {
    const k = path.basename(d).replace(/-[^-]+$/, '');
    nhom.set(k, [...(nhom.get(k) || []), { d, t: lanDungCuoi(d, false) }]);
  }
  for (const ds of nhom.values()) giuDotMoiNhat(ds);
}

// Tính từ lần dựng gần nhất, không từ lúc chạy: nghỉ vài ngày thì bản đang dùng vẫn còn.
const moiNhat = [...conLai, ...ngoai].reduce((t, x) => Math.max(t, x.t), 0);
for (const x of ngoai) {
  if (moiNhat - x.t > soNgay * 24 * GIO) xoa(x.d, co(x.d));
  else conLai.push(x);
}

for (const x of conLai) x.byte = co(x.d);
let tong = conLai.reduce((t, x) => t + x.byte, 0);
let soGiu = conLai.length;
conLai.sort((a, b) => a.t - b.t);
for (const x of conLai) {
  if (tong <= tran) break;
  if (moiNhat - x.t <= LUOT_GAN_NHAT) break;
  if (xoa(x.d, x.byte)) {
    tong -= x.byte;
    soGiu--;
  }
}

const gb = (b) => (b / 2 ** 30).toFixed(1);
const cau =
  `${thuXem ? 'Sẽ xóa' : 'Đã xóa'} ${kq.xoa} bản dựng thừa, ${gb(kq.byte)} GB; giữ ${soGiu} bản, ${gb(tong)} GB` +
  (tong > tran ? `; vẫn quá mức trần ${gb(tran)} GB vì lượt dựng gần nhất cần chừng đó` : '') +
  (kq.loi ? `; ${kq.loi} chỗ không xóa được` : '');
if (!thuXem) {
  try {
    fs.writeFileSync(nhatKy, `${new Date().toISOString()} ${cau}\n`);
  } catch {}
}
thoat(kq.loi ? 1 : 0, cau);
