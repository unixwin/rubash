"""C84 grammar. Each integer seed starts an independent derivation."""
from pathlib import Path
from random import Random

HERE = Path(__file__).resolve().parent
SEEDS = range(500000, 502000)
CORPUS = HERE / "corpus"


class Grammar:
    def __init__(self, seed):
        self.rng = Random(seed)
        self.features = set()
        self.setup = {}
        self.values = {
            "x": self.pick("aba", "a b a", "Az ab", "a/a.b", "a*b?", "a:b:c", "a  B", "abBA", ""),
            "n": str(self.rng.randint(1, 5)),
            "a": self.pick("('a b' '' aba)", "(A 'b c' a)", "('' 'a*' 'a:a')", "(ba aaa 'x y')"),
            "p": self.pick("a", "a?", "?b*", "[aB]", "*a", "a*", "?"),
            "g": self.pick("a*", "[ab]?", "*", "?", "a?", "[!x]*", "z*"),
            "@": self.pick("'a b' '' ba", "A 'ab c' a", "'' 'a*' 'x y'", "a bb aba"),
        }

    def pick(self, *items):
        return self.rng.choice(items)

    def var(self, name):
        value = self.values[name]
        if name == "@":
            line = "set -- " + value
        elif name in ("n", "a"):
            line = f"{name}={value}"
        else:
            line = f"{name}='{value}'"
        self.setup[name] = line
        return name

    def length(self):
        self.features.add("parameter")
        name = self.pick("x", "@", "a", "a")
        key = self.var(name)
        if name == "a":
            key += self.pick("[@]", "[*]", "[0]", "[1]")
        return "${#" + key + "}"

    # Keep recursive numeric operands separate from arbitrary shell words.
    def number(self, depth):
        kind = self.rng.randrange(11 if depth else 4)
        if kind == 0:
            return str(self.rng.randrange(6))
        if kind == 1:
            return self.var("n")
        if kind == 2:
            return self.length()
        if kind == 3:
            self.features.add("parameter")
            return "${u:-" + str(self.rng.randrange(1, 6)) + "}"
        if kind == 4:
            self.features.add("parameter")
            return "${u:-" + self.arith(depth - 1) + "}"
        if kind == 5:
            self.features.add("command substitution")
            return "$(printf %s " + self.arith(depth - 1) + ")"
        if kind == 6:
            return self.arith(depth - 1)
        if kind == 7:
            return "(" + self.number(depth - 1) + "?" + self.number(0) + ":" + self.number(0) + ")"
        op = self.pick("+", "-", "*", "^", "&", "|", "==", "!=", "<", ">")
        return f"({self.number(depth - 1)} {op} {self.number(depth - 1)})"

    def arith(self, depth=2):
        self.features.add("arithmetic")
        return "$((" + self.number(depth) + self.pick("", " + 1", " % 3", " & 3", " * 2") + "))"

    def param(self, depth):
        self.features.add("parameter")
        kind = self.rng.randrange(13 if depth else 9)
        if kind == 0:
            return self.length()
        if kind == 1:
            self.var("x")
            self.setup["r"] = "r=x"
            return "${!r}"
        if kind == 2:
            self.var("a")
            return "${a[" + self.arith(1) + "%3]}"
        if kind == 3:
            self.var("@")
            return self.pick("$@", "$*", "${@:1:2}", "${@: -2}", "${2:-x}", "${@//a/B}")
        if kind >= 9:
            op = self.pick("u:-", "u-", "w:=", "x:+", "x:-", "a[1]:-")
            if op[0] in ("x", "a"):
                self.var(op[0])
            return "${" + op + self.word(depth - 1, inner=True) + "}"
        name = self.pick("x", "x", "a", "a")
        key = self.var(name)
        if name == "a":
            key += self.pick("[@]", "[*]", "[1]", "[@]")
        if kind == 4:
            op = self.pick("", "^^", ",,", "^a", "@Q", "@U", "^^[ab]")
        elif kind == 5:
            op = self.pick("#", "##", "%", "%%") + self.pattern("a*", "*a", "[aA]?")
        elif kind == 6:
            offset = self.pick("-1", "1", "") or self.arith(1)
            size = self.pick("1", "2", "") or self.arith(1)
            op = ": " + offset + ":" + size
        else:
            op = self.pick("/", "//", "/#", "/%") + self.pattern("a", "[ab]", "?")
            op += "/" + (self.arith(1) if self.rng.randrange(5) == 0 else self.pick("X", "<&>", "", "${n:-Z}"))
        return "${" + key + op + "}"

    def pattern(self, *patterns):
        return self.pick(*patterns, "") or "$" + self.var("p")

    def glob(self):
        self.features.add("pathname")
        option = self.pick("", "", "", "", "nullglob", "dotglob", "nocaseglob", "globstar")
        if option:
            self.setup[option] = "shopt -s " + option
        base = "d/**/" if option == "globstar" else self.pick("d/", "d/", "d/", "d/*/")
        pattern = self.pick("a*", "[ab]?", "[!b]*", "*", "?[12]", "{a,b}*", "a' '*", ".*", "z?")
        kind = self.rng.randrange(5)
        if kind == 0:
            self.features.add("parameter")
            pattern = "$" + self.var("g")
        elif kind == 1:
            pattern = "${u:-" + pattern + "}"
            self.features.add("parameter")
        elif kind == 2:
            pattern = self.pick("?", "a*", "[ab]") + "$((" + self.number(1) + " % 2 + 1))"
            self.features.add("arithmetic")
        elif kind == 3:
            self.features.add("command substitution")
            self.features.add("parameter")
            pattern = '$(printf %s "' + "$" + self.var("g") + '")'
        return base + pattern + self.pick(".txt", ".*", "*", ".?xt", "")

    def process(self, depth):
        self.features.add("process substitution")
        body = self.print_args(depth)
        if not depth:
            return "cat <(" + body + ")"
        kind = self.rng.randrange(6)
        if kind == 0:
            return body + " > >(cat)"
        if kind == 1:
            return "cat < <(" + body + ")"
        if kind == 2:
            return "cat <(" + body + ") <(" + self.print_args(0) + ")"
        if kind == 3:
            return "cat <(cat <(" + body + "))"
        return "cat <(" + body + ")"

    def word(self, depth, inner=False):
        kind = self.pick("p", "p", "p", "a", "g", *(
            ("join", "cmd", "proc", "default") if depth else ()
        ))
        if kind == "g":
            return self.glob()
        if kind == "p":
            raw = self.param(depth)
        elif kind == "a":
            raw = self.arith()
        elif kind == "join":
            return self.pick("L", "a", "pre") + self.word(depth - 1) + self.pick("R", ":$#", "_")
        elif kind == "default":
            self.features.add("parameter")
            raw = "${v:-" + self.word(depth - 1, inner=True) + "}"
        else:
            self.features.add("command substitution")
            body = self.print_args(depth - 1) if kind == "cmd" else self.process(depth - 1)
            raw = "$(" + body + ")"
        if not inner and self.rng.randrange(3):
            return '"' + raw + '"'
        return raw

    def args(self, depth):
        words = [self.word(depth)] + [self.word(0) for _ in range(self.rng.randrange(1, 3))]
        if depth and "arithmetic" not in self.features and "command substitution" not in self.features:
            words.append("$((" + self.length() + self.pick(" + ", " - ", " * ") + self.number(1) + "))")
            self.features.add("arithmetic")
        return " ".join(words)

    def print_args(self, depth):
        fmt = self.pick(r"'<%s>\n'", r"'[%s]'", r"'%s\n'", r"'%s:'")
        return "printf " + fmt + " " + self.args(depth)

    def script(self):
        kind = self.rng.randrange(12)
        depth = self.pick(1, 2, 2, 3)
        if kind < 4:
            body = self.process(depth)
        elif kind < 6:
            body = self.print_args(depth)
        elif kind == 6:
            body = "for i in " + self.args(depth) + r"""; do printf '<%s>\n' "$i"; done"""
        elif kind == 7:
            body = "b=(" + self.args(depth) + ')\n' + r'''printf '%s\n' "${#b[@]}" "${b[@]}"'''
        elif kind == 8:
            self.features.add("command substitution")
            body = 's=$(' + self.print_args(depth) + ')\n' + r'''printf '%s\n' "${s//a/_}"'''
        elif kind == 9:
            body = "set -- " + self.args(depth) + '\n' + r'''printf '%s\n' "$#" "$@"'''
        elif kind == 10:
            body = self.print_args(depth) + " >&2"
        else:
            body = "b=(" + self.args(depth) + ')\n' + '(( ${#b[@]} > ' + self.arith() + ' ))'
        if kind in (6, 7, 8, 9, 11) or "$#" in body:
            self.features.add("parameter")
        return "\n".join([*self.setup.values(), body, ""]).encode("ascii")


def derive(seed):
    grammar = Grammar(seed)
    script = grammar.script()
    return script, sorted(grammar.features)


if __name__ == "__main__":
    CORPUS.mkdir(exist_ok=True)
    sources = set()
    for seed in SEEDS:
        script, _ = derive(seed)
        if script in sources:
            raise ValueError(f"duplicate at {seed}")
        sources.add(script)
        (CORPUS / f"{seed}.sh").write_bytes(script)
    print(f"Wrote {len(sources)} distinct scripts to {CORPUS}")
