// Nx runtime input: one digest of the part of the justfile a task runs, so an edit to
// another recipe leaves the task's hash, and the proven result under it, where they are.
//
//   node scripts/nx-recipe-input.mjs RECIPE... [--variable NAME]...
//
// It covers each named recipe and what it reaches: its dependencies, the variables its
// text uses, any recipe a `just` line in its text names, the same through each script its
// text names, every exported variable (they reach every recipe's environment) and the
// settings. `--variable` adds one the task reads some other way. It is a runtime input and
// not a file input because Nx's affected selection reads a file input as "this project is
// touched"; `justfileSelection` in nx.base.json is what selects, and a selected task whose digest
// did not move replays.
//
// Nx hashes a failed runtime command's output as an ordinary input, so a failure prints a
// value unique to this attempt: it cannot be mistaken for a digest, and no two attempts
// can share a replayable key.
import { execFileSync } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";

// A line that runs just: as its command, after a shell separator or an environment
// prefix, or as a program name in quotes. A message naming a recipe does not run it.
const COMMENT = /^\s*(?:#|\/\/)/;
const RUNS_JUST =
  /(?:^[\s@-]*|[;&|(]\s*|\b(?:then|do|else|exec)\s+|=\S*\s+)just\s+(.*)$|["']just["'],\s*\[?(.*)$/;
const SCRIPT_PATH = /[\w./-]+\.(?:sh|mjs|py)\b/g;

function parseArguments(args) {
  const recipes = [];
  const variables = [];
  for (let at = 0; at < args.length; at++) {
    if (args[at] !== "--variable") recipes.push(args[at]);
    else if (args[++at]) variables.push(args[at]);
    else throw new Error("--variable names no variable");
  }
  if (!recipes.length && !variables.length) throw new Error("name a recipe or a --variable");
  return { recipes, variables };
}

// Every expression form just's dump writes. A form this does not know could hide a
// variable from the digest, so it fails until it is added here.
const EXPRESSIONS = new Set([
  "variable",
  "concatenate",
  "join",
  "call",
  "if",
  "==",
  "!=",
  "=~",
  "evaluate",
  "and",
  "or",
  "assert",
  "format",
]);

// The variables one expression uses, from just's own parse: text and an absent value use
// none, and a use is the two-element ["variable", name], at any depth.
function variablesIn(expression, found = new Set()) {
  if (expression === null || typeof expression === "string") return found;
  const unknown = () =>
    new Error(`just's dump holds an unknown expression: ${JSON.stringify(expression)}`);
  if (!Array.isArray(expression) || !EXPRESSIONS.has(expression[0])) throw unknown();
  if (expression[0] === "variable") {
    if (expression.length !== 2 || typeof expression[1] !== "string") throw unknown();
    found.add(expression[1]);
    return found;
  }
  for (const part of expression.slice(1)) variablesIn(part, found);
  return found;
}

// A body is its lines, each of text and expressions; the text scans as the file does.
const textOf = (body) =>
  body.map((line) => line.filter((part) => typeof part === "string").join("")).join("\n");

function reached(
  dump,
  { recipes, variables },
  read = (path) => (existsSync(path) ? readFileSync(path, "utf8") : ""),
) {
  const reachedRecipes = new Set();
  const reachedVariables = new Set(variables);
  for (const [name, assignment] of Object.entries(dump.assignments))
    if (assignment.export) reachedVariables.add(name);
  const seenScripts = new Set();
  const namesIn = (text) => {
    for (const line of text.split("\n")) {
      const invoked = COMMENT.test(line) ? null : line.match(RUNS_JUST);
      if (!invoked) continue;
      for (const word of (invoked[1] ?? invoked[2]).split("#")[0].split(/[^\w-]+/)) {
        if (word in dump.recipes) visit(word);
        else if (word in dump.assignments) reachedVariables.add(word);
      }
    }
  };
  const scriptsIn = (text) => {
    for (const [path] of text.matchAll(SCRIPT_PATH)) {
      if (seenScripts.has(path)) continue;
      seenScripts.add(path);
      const script = read(path);
      namesIn(script);
      scriptsIn(script);
    }
  };
  const visit = (name) => {
    const recipe = dump.recipes[name];
    if (!recipe) throw new Error(`the justfile has no recipe '${name}'`);
    if (reachedRecipes.has(name)) return;
    reachedRecipes.add(name);
    // A name the recipe takes as a parameter is that argument, not the justfile's variable
    // of the name: just binds it first, so a variable it shadows is not reached through it.
    const parameters = new Set(recipe.parameters.map((parameter) => parameter.name));
    const reach = (expression) => {
      for (const use of variablesIn(expression))
        if (!parameters.has(use)) reachedVariables.add(use);
    };
    for (const dependency of recipe.dependencies) {
      visit(dependency.recipe);
      dependency.arguments.forEach(reach);
    }
    // A line is text and interpolations, each interpolation a one-element list around its
    // expression.
    for (const line of recipe.body)
      for (const part of line) {
        if (typeof part === "string") continue;
        if (!Array.isArray(part) || part.length !== 1)
          throw new Error(`just's dump holds an unknown line part: ${JSON.stringify(part)}`);
        reach(part[0]);
      }
    for (const parameter of recipe.parameters) reach(parameter.default);
    const text = textOf(recipe.body);
    namesIn(text);
    scriptsIn(text);
  };
  recipes.forEach(visit);
  // A variable's own value can use another.
  for (let previous = -1; previous !== reachedVariables.size; ) {
    previous = reachedVariables.size;
    for (const name of [...reachedVariables]) {
      const assignment = dump.assignments[name];
      if (!assignment) throw new Error(`the justfile has no variable '${name}'`);
      for (const use of variablesIn(assignment.value)) reachedVariables.add(use);
    }
  }
  return { recipes: [...reachedRecipes].sort(), variables: [...reachedVariables].sort() };
}

// just's dump is another program's output, and the digest only covers what this reads of
// it: a shape it does not know must fail rather than digest less than the task runs.
function validated(dump) {
  const isObject = (value) => typeof value === "object" && value !== null && !Array.isArray(value);
  if (!isObject(dump?.recipes) || !isObject(dump.assignments) || !isObject(dump.settings))
    throw new Error("just's dump carries no recipes, assignments or settings");
  for (const [name, recipe] of Object.entries(dump.recipes)) {
    const lists = [recipe?.body, recipe?.dependencies, recipe?.parameters];
    if (!lists.every(Array.isArray) || !recipe.body.every(Array.isArray))
      throw new Error(`just's dump gives recipe '${name}' an unknown shape`);
  }
  for (const [name, assignment] of Object.entries(dump.assignments))
    if (!isObject(assignment) || !("value" in assignment) || typeof assignment.export !== "boolean")
      throw new Error(`just's dump gives variable '${name}' an unknown shape`);
  return dump;
}

function digestOf(dump, reach) {
  const describe = (recipe) => ({ ...recipe, doc: undefined, namepath: undefined });
  const content = {
    settings: dump.settings,
    recipes: reach.recipes.map((name) => [name, describe(dump.recipes[name])]),
    variables: reach.variables.map((name) => [name, dump.assignments[name]]),
  };
  return createHash("sha256").update(JSON.stringify(content)).digest("hex");
}

function actionFor(error) {
  if (error.code === "ENOENT")
    return "install just, at the version .github/ci-tool-versions.json pins, then re-run";
  if (error.status !== undefined)
    return "fix the justfile: `just --dump` above says what it could not read";
  if (error instanceof SyntaxError || /just's dump/.test(error.message))
    return "use the just .github/ci-tool-versions.json pins, or teach scripts/nx-recipe-input.mjs this dump's shape";
  if (/the justfile has no/.test(error.message))
    return "name what the justfile defines (`just --list`), in this target's inputs in its project.json";
  if (/names no variable|name a recipe/.test(error.message))
    return "run 'node scripts/nx-recipe-input.mjs RECIPE... [--variable NAME]...'";
  return "fix what the message above names, then re-run";
}

try {
  const wanted = parseArguments(process.argv.slice(2));
  const dump = validated(
    JSON.parse(
      execFileSync("just", ["--dump", "--dump-format", "json"], {
        encoding: "utf8",
        maxBuffer: 64 * 1024 * 1024,
      }),
    ),
  );
  process.stdout.write(`${digestOf(dump, reached(dump, wanted))}\n`);
} catch (error) {
  const unique = randomUUID();
  process.stdout.write(`recipe-input-failed-${unique}\n`);
  process.stderr.write(
    `nx-recipe-input: ${error.message} (${unique})\nACTION: ${actionFor(error)}\n`,
  );
  process.exitCode = 1;
}
