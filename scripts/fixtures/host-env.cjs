// Standalone fixture hosts must stay offline even outside CI.
module.exports = (env = process.env) => ({ ...env, DECK_UPDATE_DISABLED: '1' });
