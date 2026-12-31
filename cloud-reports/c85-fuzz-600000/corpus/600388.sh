x=ab
case "$x$i" in
  a*)
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    set -o pipefail
    {
      [[ $x = a* ]] && {
        for i in 1 2 3; do
          for j in a b; do
            x+=a
            x+=z
            printf '%s\n' "77:$?:$x"
            false
            if (( i > 1 )); then continue 2; fi
          done
        done
      } || echo "fallback:$?"
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    trap - RETURN
  ;;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
