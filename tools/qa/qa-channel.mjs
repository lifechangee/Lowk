export const QA_MARKERS = ['x-lowk-qa-token', 'QA CONTROL CHANNEL ENABLED'];

export const qaMarkersIn = (binary) => QA_MARKERS.filter((m) => binary.includes(m));
