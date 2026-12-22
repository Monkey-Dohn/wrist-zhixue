/**
 * 腕上智学网 · 演示数据
 * 未登录 / 未连接 AstroBox 插件时用于预览界面，全部为虚构的示例数据。
 */

export const DEMO_STUDENT = {
  name: '林知远',
  school: '福州某中学',
  clazz: '高二(3)班',
  grade: '高二',
  loginName: 'zx2025001',
};

export const DEMO_EXAMS = [
  {
    id: 'demo-2026-mid',
    name: '2026-2027学年第一学期期中考试',
    date: '2026-11-12',
    status: '已出分',
    isFinal: false,
  },
  {
    id: 'demo-2026-m1',
    name: '2026-2027学年第一学期10月月考',
    date: '2026-10-09',
    status: '已出分',
    isFinal: false,
  },
  {
    id: 'demo-2026-open',
    name: '2026-2027学年第一学期开学考',
    date: '2026-09-03',
    status: '已出分',
    isFinal: false,
  },
  {
    id: 'demo-2026-final',
    name: '2025-2026学年第二学期期末考试',
    date: '2026-07-01',
    status: '已出分',
    isFinal: true,
  },
];

export const DEMO_REPORTS = {
  'demo-2026-mid': {
    examId: 'demo-2026-mid',
    examName: '2026-2027学年第一学期期中考试',
    date: '2026-11-12',
    totalScore: 578,
    standardScore: 750,
    classRank: 8,
    gradeRank: 62,
    subjects: [
      { name: '语文', score: 109, standardScore: 150 },
      { name: '数学', score: 121, standardScore: 150 },
      { name: '英语', score: 112, standardScore: 150 },
      { name: '物理', score: 78, standardScore: 100 },
      { name: '化学', score: 81, standardScore: 100 },
      { name: '生物', score: 77, standardScore: 100 },
    ],
  },
  'demo-2026-m1': {
    examId: 'demo-2026-m1',
    examName: '2026-2027学年第一学期10月月考',
    date: '2026-10-09',
    totalScore: 561,
    standardScore: 750,
    classRank: 11,
    gradeRank: 87,
    subjects: [
      { name: '语文', score: 106, standardScore: 150 },
      { name: '数学', score: 115, standardScore: 150 },
      { name: '英语', score: 110, standardScore: 150 },
      { name: '物理', score: 76, standardScore: 100 },
      { name: '化学', score: 78, standardScore: 100 },
      { name: '生物', score: 76, standardScore: 100 },
    ],
  },
  'demo-2026-open': {
    examId: 'demo-2026-open',
    examName: '2026-2027学年第一学期开学考',
    date: '2026-09-03',
    totalScore: 548,
    standardScore: 750,
    classRank: 14,
    gradeRank: 105,
    subjects: [
      { name: '语文', score: 103, standardScore: 150 },
      { name: '数学', score: 112, standardScore: 150 },
      { name: '英语', score: 108, standardScore: 150 },
      { name: '物理', score: 74, standardScore: 100 },
      { name: '化学', score: 76, standardScore: 100 },
      { name: '生物', score: 75, standardScore: 100 },
    ],
  },
  'demo-2026-final': {
    examId: 'demo-2026-final',
    examName: '2025-2026学年第二学期期末考试',
    date: '2026-07-01',
    totalScore: 590,
    standardScore: 750,
    classRank: 6,
    gradeRank: 48,
    subjects: [
      { name: '语文', score: 112, standardScore: 150 },
      { name: '数学', score: 124, standardScore: 150 },
      { name: '英语', score: 114, standardScore: 150 },
      { name: '物理', score: 80, standardScore: 100 },
      { name: '化学', score: 82, standardScore: 100 },
      { name: '生物', score: 78, standardScore: 100 },
    ],
  },
};

/** 学科主题色（用于成绩列表左侧的小圆点） */
export const SUBJECT_COLORS = {
  语文: '#E8771B',
  数学: '#2F70D8',
  英语: '#7C4DDB',
  物理: '#0A8FA8',
  化学: '#149447',
  生物: '#5B9A16',
  政治: '#D33A3A',
  历史: '#B27A08',
  地理: '#0E9384',
  技术: '#5B6B82',
};

export function getSubjectColor(name) {
  if (SUBJECT_COLORS[name]) return SUBJECT_COLORS[name];
  let hash = 0;
  const text = String(name || '');
  for (let i = 0; i < text.length; i += 1) {
    hash = (hash * 31 + text.charCodeAt(i)) % 360;
  }
  const palette = ['#2F70D8', '#7C4DDB', '#0A8FA8', '#149447', '#E8771B', '#B27A08', '#D33A3A', '#0E9384'];
  return palette[Math.abs(hash) % palette.length];
}