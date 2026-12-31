x=ab
case "$x" in
  a|b?)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        {
          read -r v
          (
            set -m
            (
              [[ $x = a* ]] && {
                for i in 1 2 3; do
                  x+=a
                  x+=z
                  printf '%s\n' "58:$x" >&2
                  (exit 2)
                  if (( i > 1 )); then break; fi
                done
              } || echo "fallback:$?"
            ) &
            wait -n -p who
            echo "wait:$?:${who:+set}"
          )
        } 2>&1 >out <<<"in-$x"
        echo "fd:$?"
        while IFS= read -r v; do echo "file:$v"; done <out
        return 0
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
