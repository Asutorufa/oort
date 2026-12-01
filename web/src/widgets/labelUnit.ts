/**
 * Models often put a unit in a label ("单价（元/人/月）"). When the parentheses clearly hold a
 * unit, it moves into the input; any other parenthetical stays part of the label.
 */
const UNIT = /^(?:(?:[¥￥$€£₩₹₽฿]|元|万元|亿元|円|万円|원|만원|USD|CNY|JPY|EUR|KRW|万|%|‰|人|名|个|件|次|年|月|个月|天|日|周|小时|分钟|秒|개월|시간|분|초|ヶ月|時間|分|歳|岁|g|kg|mg|ml|L|m|cm|mm|km|㎡|m²|GB|MB|TB|ms|s|min|h)(?:\/(?:人|名|个|件|次|年|月|天|日|周|小时|分钟|秒|user|seat|month|mo|year|yr|day|hour|h|s))*)$/i;
const BARE_CURRENCY_SYMBOL = /^[¥￥$€£₩₹₽฿]$/;

export function splitUnit(label: string): { label: string; prefix?: string; unit?: string } {
  const m = /^(.*?)\s*[（(]\s*([^（()）]{1,12}?)\s*[)）]\s*$/.exec(label);
  if (!m || !m[1] || !UNIT.test(m[2])) return { label };
  if (BARE_CURRENCY_SYMBOL.test(m[2])) return { label: m[1], prefix: m[2] };
  return { label: m[1], unit: m[2] };
}
