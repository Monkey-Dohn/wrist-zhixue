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

/** 演示用小题分与答题卡（全部为虚构示例） */
export function getDemoChecksheet(examId, subjectName) {
  const report = DEMO_REPORTS[examId] || DEMO_REPORTS['demo-2026-mid'];
  let subj = null;
  for (let i = 0; i < report.subjects.length; i += 1) {
    if (report.subjects[i].name === subjectName) {
      subj = report.subjects[i];
      break;
    }
  }
  const total = subj ? subj.score : 100;
  const full = subj ? subj.standardScore : 150;
  return {
    examId,
    paperId: 'demo-paper',
    subjectName: subjectName || '数学',
    examName: report.examName,
    totalScore: total,
    standardScore: full,
    topics: [
      {
        title: '第1题',
        score: 5,
        standardScore: 5,
        subTopics: [
          { title: '(1)', score: 2, standardScore: 2 },
          { title: '(2)', score: 3, standardScore: 3 },
        ],
      },
      {
        title: '第2题',
        score: 4,
        standardScore: 6,
        subTopics: [
          { title: '(1)', score: 2, standardScore: 2 },
          { title: '(2)', score: 1, standardScore: 2 },
          { title: '(3)', score: 1, standardScore: 2 },
        ],
      },
      {
        title: '第3题',
        score: 10,
        standardScore: 12,
        subTopics: [
          { title: '(1)', score: 4, standardScore: 4 },
          { title: '(2)', score: 6, standardScore: 8 },
        ],
      },
    ],
    sheetImages: ['/common/demo_sheet.png'],
  };
}

/** 演示用 AI 错题本（虚构示例） */
export function getDemoErrorbook() {
  return {
    topics: [
      {
        title: '第12题',
        score: 3,
        standardScore: 5,
        content: '已知函数 f(x)=x³-3x+1，求 f(x) 在区间 [-2, 2] 上的最大值与最小值。',
        answer: '最大值为 3，最小值为 -1。',
        analysis: '先求导得到 f’(x)=3x²-3=3(x+1)(x-1)，再比较端点与极值点的函数值即可。',
        isCorrect: false,
      },
      {
        title: '第18题',
        score: 4,
        standardScore: 8,
        content: '在三角形 ABC 中，已知 a=3，b=4，C=60°，求边 c 的长度与三角形面积。',
        answer: 'c=√13，面积为 3√3。',
        analysis: '先用余弦定理 c²=a²+b²-2ab·cosC，再用面积公式 S=1/2·ab·sinC。',
        isCorrect: false,
      },
    ],
  };
}

/** 演示用在线作业列表（虚构示例） */
export function getDemoHomeworks() {
  const now = Date.now();
  const day = 24 * 60 * 60 * 1000;
  return {
    pending: [
      {
        id: 'demo-hw-1',
        title: '数学：导数综合练习',
        typeName: '在线作业',
        typeCode: '105',
        subject: '数学',
        beginTime: now - day,
        endTime: now + 2 * day,
        allowMakeup: true,
        completed: false,
      },
      {
        id: 'demo-hw-2',
        title: '语文：文言文阅读训练',
        typeName: '自由出题',
        typeCode: '102',
        subject: '语文',
        beginTime: now - 2 * day,
        endTime: now + 5 * day,
        allowMakeup: false,
        completed: false,
      },
      {
        id: 'demo-hw-3',
        title: '英语：完形填空专项',
        typeName: '在线作业',
        typeCode: '105',
        subject: '英语',
        beginTime: now - 3 * day,
        endTime: now - day,
        allowMakeup: true,
        completed: false,
      },
    ],
    completed: [
      {
        id: 'demo-hw-4',
        title: '物理：牛顿第二定律练习',
        typeName: '在线作业',
        typeCode: '105',
        subject: '物理',
        beginTime: now - 4 * day,
        endTime: now - 2 * day,
        allowMakeup: false,
        completed: true,
      },
      {
        id: 'demo-hw-5',
        title: '化学：元素周期律小测',
        typeName: '在线作业',
        typeCode: '105',
        subject: '化学',
        beginTime: now - 6 * day,
        endTime: now - 4 * day,
        allowMakeup: true,
        completed: true,
      },
    ],
    fetchedAt: now,
  };
}