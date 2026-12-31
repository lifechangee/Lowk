export const QA_MARKERS = ['x-lowk-qa-token', 'LOWK_QA_PORT', 'LOWK_QA_TOKEN'];

export const qaMarkersIn = (binary) => QA_MARKERS.filter((m) => binary.includes(m));
