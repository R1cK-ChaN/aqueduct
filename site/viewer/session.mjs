// A classic script can load from disk. The reader worker uses the same factory.
function sessionTools() {
  const scale = 100_000_000n;
  const decimalPattern = /^-?(?:0|[1-9][0-9]*)(?:\.[0-9]{0,7}[1-9])?$/;
  const naturalPattern = /^(?:0|[1-9][0-9]*)$/;
  const integerPattern = /^(?:0|-?[1-9][0-9]*)$/;

  function isDecimal(value) {
    return typeof value === 'string' && value !== '-0' && decimalPattern.test(value);
  }

  function fixed(value) {
    if (!isDecimal(value)) throw new Error('Expected a canonical decimal with at most eight places.');
    const negative = value.startsWith('-');
    const [whole, fraction = ''] = (negative ? value.slice(1) : value).split('.');
    const magnitude = BigInt(whole + fraction.padEnd(8, '0'));
    return negative ? -magnitude : magnitude;
  }

  function formatFixed(value) {
    const magnitude = value < 0n ? -value : value;
    const fraction = (magnitude % scale).toString().padStart(8, '0').replace(/0+$/, '');
    return (value < 0n ? '-' : '') + (magnitude / scale) + (fraction ? '.' + fraction : '');
  }

  function expect(description, accepts) {
    return (value, path) => {
      if (!accepts(value)) throw new Error(path + ' must be ' + description + '.');
    };
  }

  const text = expect('a string', value => typeof value === 'string');
  const bool = expect('a boolean', value => typeof value === 'boolean');
  const count = expect('a nonnegative integer', value => Number.isInteger(value) && value >= 0);
  const object = expect('an object', value => value !== null && typeof value === 'object' && !Array.isArray(value));
  const decimal = expect('a canonical decimal string with at most eight places', isDecimal);
  const natural = expect('a nonnegative integer string', value => typeof value === 'string' && naturalPattern.test(value));
  const integer = expect('a signed integer string', value => typeof value === 'string' && integerPattern.test(value));
  const cloid = expect('a client order ID', value => typeof value === 'string' && /^0x[0-9a-f]{32}$/.test(value));
  const sha256 = expect('a string of 64 lowercase hexadecimal digits',
    value => typeof value === 'string' && /^[0-9a-f]{64}$/.test(value));

  function oneOf(...values) {
    return expect('one of ' + values.join(', '), value => values.includes(value));
  }

  function nullable(check) {
    return (value, path) => {
      if (value !== null) check(value, path);
    };
  }

  function arrayOf(check) {
    return (value, path) => {
      if (!Array.isArray(value)) throw new Error(path + ' must be an array.');
      value.forEach((item, index) => check(item, path + '[' + index + ']'));
    };
  }

  function field(value, key, path) {
    if (!Object.hasOwn(value, key)) throw new Error('Missing field ' + path + '.' + key + '.');
    return value[key];
  }

  function checkOrder(value, keys, path) {
    const actual = Object.keys(value);
    if (actual.length !== keys.length || keys.some((key, index) => key !== actual[index])) {
      throw new Error(path + ' requires these fields in order: ' + keys.join(', ') + '.');
    }
  }

  function fields(schema, keys = Object.keys(schema)) {
    const entries = Object.entries(schema);
    return (value, path) => {
      object(value, path);
      for (const [key, check] of entries) {
        check(field(value, key, path), path + '.' + key);
      }
      if (keys) checkOrder(value, keys, path);
    };
  }

  function parameters(value, path) {
    object(value, path);
    for (const [key, setting] of Object.entries(value)) text(setting, path + '.' + key);
  }

  const simFields = {
    model: text, order_latency_ns: text, report_latency_ns: text, maker_fee_bps: text, min_order_notional_usd: text,
  };
  const strictTradeThrough = fields(simFields);
  const l2Queue = fields({
    ...simFields,
    cancel_placement: oneOf('back'),
    jump_share(value, path) {
      const share = fixed(value);
      if (share < 0n || share > scale) throw new Error(path + ' must be from 0 through 1.');
    },
  });
  const fixedSpread = fields({ half_spread_quote_per_base: text, qty_base: text });

  function simulator(value, path) {
    parameters(value, path);
    const model = field(value, 'model', path);
    if (model === 'strict_trade_through') strictTradeThrough(value, path);
    if (model === 'l2_queue') l2Queue(value, path);
  }

  const rule = fields({ effective_from: integer, sz_decimals: count, asset_id: natural }, null);
  function rules(value, path) {
    arrayOf(rule)(value, path);
    let previous = null;
    for (const item of value) {
      if (Object.keys(item).join(',') !== 'effective_from,sz_decimals,asset_id') {
        throw new Error(path + ' requires effective_from, sz_decimals and asset_id in that order.');
      }
      const start = BigInt(item.effective_from);
      if (start < -(1n << 63n) || start >= 1n << 63n) throw new Error(path + '.effective_from exceeds signed 64-bit range.');
      if (previous !== null && start <= previous) throw new Error(path + '.effective_from must strictly increase.');
      if (item.sz_decimals > 6) throw new Error(path + '.sz_decimals exceeds 6.');
      if (BigInt(item.asset_id) >= 1n << 64n) throw new Error(path + '.asset_id exceeds unsigned 64-bit range.');
      previous = start;
    }
  }

  const startSchema = {
    kind: text, schema_version: oneOf(1, 2, 4, 5), commit: text, dirty: bool, driver: oneOf('paper', 'backtest'),
    network: oneOf('testnet', 'mainnet'), source: nullable(text), coin: text, instrument: natural,
    process_start_wall_ns: nullable(integer), strategy_name: text, strategy_tag: natural,
    strategy: parameters, sim: simulator,
  };
  const startFields = fields(startSchema, null);
  const strategyIdentity = {
    4: { binary_sha256: sha256 },
    5: {
      module_sha256: sha256, module_abi: oneOf(1), wasm_profile: oneOf('core-v1'), wasmtime_version: oneOf('51.0.1'),
      runtime_target: expect('a nonempty string', value => typeof value === 'string' && value.length > 0),
      build_fuel: oneOf(1_000_000_000), event_fuel: oneOf(100_000_000), memory_bytes: oneOf(268_435_456),
    },
  };

  function start(row, path) {
    startFields(row, path);
    if (BigInt(row.strategy_tag) > 255n) throw new Error('start.strategy_tag exceeds 255.');
    const keys = Object.keys(startSchema);
    const identity = strategyIdentity[row.schema_version];
    if (identity) {
      for (const [key, check] of Object.entries(identity)) check(field(row, key, path), path + '.' + key);
      keys.splice(keys.indexOf('dirty') + 1, 0, ...Object.keys(identity));
    } else if (row.strategy_name === 'fixed_spread') {
      fixedSpread(row.strategy, path + '.strategy');
    }
    if (row.schema_version !== 1) {
      rules(field(row, 'rules', path), path + '.rules');
      if (row.schema_version === 2 && !row.rules.length) throw new Error(path + '.rules must contain at least one rule.');
      keys.push('rules');
    }
    checkOrder(row, keys, path);
  }

  const side = oneOf('buy', 'sell');
  const rejection = oneOf('would_cross', 'below_min_notional', 'invalid_order',
    'duplicate_client_order_id', 'unknown_order', 'unsupported');
  const raw = fields({ file_index: natural, record_index: natural });
  const boundary = {
    last_raw: nullable(raw),
    manifest: arrayOf(fields({ path: text, file_seq: nullable(natural), sha256: text })),
    late_print_misses: fields({ trades: count, qty: decimal }),
  };
  const exclusions = arrayOf(text);
  const pnl = fields({
    excluded(value, path) {
      exclusions(value, path);
      if (value.length !== 1 || value[0] !== 'funding') throw new Error(path + ' must contain only funding.');
    },
    cash: decimal, position: decimal, mark_px: nullable(decimal),
    mark_ts_exch_ns: nullable(integer), notional: decimal, fees: decimal, gross: decimal,
    net: decimal, max_abs_position: decimal, min_net: decimal, min_net_ts_exch_ns: nullable(integer),
  });

  function variants(common, table) {
    const checks = Object.fromEntries(Object.entries(table).map(([name, schema]) =>
      [name, fields({ kind: text, ...common, variant: text, ...schema })]));
    return (row, path) => {
      const name = field(row, 'variant', path);
      text(name, path + '.variant');
      if (!Object.hasOwn(checks, name)) throw new Error('Unknown ' + path + ' variant "' + name + '".');
      checks[name](row, path);
    };
  }

  const work = { seq: natural, ts_local_ns: integer };
  const kinds = {
    start,
    action: variants(work, {
      place: { instrument: natural, cloid, side, px: decimal, qty: decimal,
        tif: oneOf('alo', 'gtc', 'ioc'), reduce_only: bool },
      modify: { instrument: natural, cloid, px: decimal, qty: decimal },
      cancel: { instrument: natural, cloid },
      cancel_all: { instrument: nullable(natural) },
    }),
    report: variants({ ...work, ts_exch_ns: integer, instrument: natural, cloid }, {
      accepted: { oid: natural },
      rejected: { reason: rejection },
      filled: { tid: natural, oid: natural, side, px: decimal, qty: decimal,
        liquidity: oneOf('maker', 'taker'), fee: decimal },
      modified: { px: decimal, qty: decimal },
      modify_rejected: { reason: rejection },
      canceled: { reason: oneOf('requested', 'venue') },
      cancel_rejected: { reason: rejection },
    }),
    gap: fields({ kind: text, ...work,
      cause: oneOf('disconnected', 'shutdown', 'dropped', 'process_change', 'truncated', 'l2_decode_error'),
      instrument: natural, raw }, ['kind', 'seq', 'cause', 'instrument', 'ts_local_ns', 'raw']),
    timer_set: fields({ kind: text, ...work, timer_id: natural, deadline_ns: integer, registration_order: natural },
      ['kind', 'seq', 'timer_id', 'ts_local_ns', 'deadline_ns', 'registration_order']),
    timer_fired: fields({ kind: text, ...work, timer_id: natural }, ['kind', 'seq', 'timer_id', 'ts_local_ns']),
    diagnostic: fields({
      kind: text, minute_start_ns: integer, callbacks: count, first_input: natural, last_input: natural,
      max_lag_ns: natural, max_lag_input: natural, max_duration_ns: natural,
      max_duration_input: natural, resident_memory_bytes: nullable(count),
    }),
    checkpoint: fields({ kind: text, cutoff_ns: integer, last_seq: nullable(natural), ...boundary }),
    end: fields({ kind: text, stop_ns: integer, ...boundary, pnl, open_orders: count, pending_actions: count,
      undelivered_reports: count, outstanding_timers: count },
      ['kind', 'stop_ns', 'last_raw', 'manifest', 'pnl', 'open_orders', 'pending_actions',
        'undelivered_reports', 'outstanding_timers', 'late_print_misses']),
  };
  const workKinds = new Set(['action', 'report', 'gap', 'timer_set', 'timer_fired']);

  function checkJsonTokens(line) {
    const scopes = [];
    let key;
    let simKeys;
    // Inspect source tokens because parsing loses their spelling and can reorder integer-like keys.
    const tokens = /("(?:\\.|[^"\\])*")(:)?|[{}]|(\s+)|-?\d+([.eE])?/g;
    for (const [token, quoted, colon, whitespace, fractionOrExponent] of line.matchAll(tokens)) {
      if (whitespace) throw new Error('Unexpected whitespace in compact JSON.');
      if (fractionOrExponent || token === '-0') throw new Error('JSON numbers must be written as canonical integers.');
      if (token === '{') {
        const names = new Set();
        if (scopes.length === 1 && key === 'sim') simKeys = names;
        scopes.push(names);
      } else if (token === '}') {
        scopes.pop();
      } else if (quoted) {
        const escaped = quoted.includes('\\');
        const value = escaped ? JSON.parse(quoted) : quoted.slice(1, -1);
        if (!value.isWellFormed() || (escaped && JSON.stringify(value) !== quoted)) {
          throw new Error('JSON strings must use canonical escaping.');
        }
        if (!colon) continue;
        key = value;
        const names = scopes.at(-1);
        if (names.has(key)) throw new Error('Duplicate field ' + key + '.');
        if (names === simKeys && key === 'model' && names.size) throw new Error('start.sim must start with model.');
        names.add(key);
      }
    }
  }

  function afterFill(totals, row) {
    const qty = fixed(row.qty);
    if (qty <= 0n) throw new Error('Fill quantity must be positive.');
    const product = fixed(row.px) * qty;
    if (product % scale !== 0n) throw new Error('Fill notional is inexact at eight decimal places.');
    const notional = product / scale;
    const sign = row.side === 'buy' ? 1n : -1n;
    return {
      position: totals.position + sign * qty,
      cash: totals.cash - sign * notional,
      fees: totals.fees + fixed(row.fee),
      notional: totals.notional + notional,
    };
  }

  function createParser() {
    let nextSeq = 0n;
    const state = {
      rows: [], start: null, end: null, error: null, fills: [],
      totals: { position: 0n, cash: 0n, fees: 0n, notional: 0n },
      pushLine, finish,
    };

    function pushLine(line) {
      if (state.error) return false;
      const index = state.rows.length;
      try {
        const row = JSON.parse(line);
        object(row, 'Row');
        checkJsonTokens(line);
        const kind = field(row, 'kind', 'row');
        text(kind, 'row.kind');
        if (index === 0 && kind !== 'start') throw new Error('The first row must be start.');
        if (state.end) throw new Error('Unexpected row after end.');
        if (index > 0 && kind === 'start') throw new Error('Unexpected second start row.');
        if (!Object.hasOwn(kinds, kind)) throw new Error('Unknown row kind "' + kind + '".');
        kinds[kind](row, kind);
        if (workKinds.has(kind)) {
          if (row.seq !== nextSeq.toString()) {
            throw new Error('Expected seq ' + nextSeq + ', found ' + row.seq + '.');
          }
          if (kind === 'report' && row.variant === 'filled') {
            const totals = afterFill(state.totals, row);
            state.fills.push({ index, ...totals });
            state.totals = totals;
          }
          nextSeq++;
        }
        if (kind === 'start') state.start = row;
        if (kind === 'end') state.end = row;
        state.rows.push(row);
        return true;
      } catch (error) {
        state.error = { line: index + 1, message: error instanceof SyntaxError ? 'Invalid JSON.' : error.message };
        return false;
      }
    }

    function finish() {
      if (!state.start && !state.error) state.error = { line: 1, message: 'The first row must be start.' };
    }

    return state;
  }

  return { createParser, fixed, formatFixed };
}

globalThis.sessionTools = sessionTools;
