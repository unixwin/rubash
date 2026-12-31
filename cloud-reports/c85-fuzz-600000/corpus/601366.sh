x=b
outer() {
  local x=$1
  inner() {
    local -i n=$#
    {
      [[ -n $x ]] && {
        set -o pipefail
        {
          case "$x$i" in
            a*|b*)
              (
                set -m
                (
                  printf '%s\0' "35:$?:$x" >&2
                  echo "err:$x" >&2
                  exit 3
                ) &
                wait -n -p who
                echo "wait:$?:${who:+set}"
              )
            ;;&
            b*|*a) echo "also:$?:$x" ;;
            *) echo "other:$x" ;;
          esac
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      } || echo "fallback:$?"
    } 3>out 2>&1 >&3
    echo "fd:$?"
    while IFS= read -r v; do echo "file:$v"; done <out
  }
  inner a "$x" || echo "caught:$?"
  echo "fn:$?:$x"
}
outer bx
