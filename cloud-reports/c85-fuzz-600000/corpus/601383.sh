x=a
if [[ -n $x ]]; then
  trap 'echo "RETURN:$?:$x" >&2' RETURN
  (
    (
      case "$x" in
        a|b?)
          outer() {
            local x=$1
            inner() {
              local v=$x
              {
                x+=z
                printf '%s ' "92:$x:$i:$j" >&2
                (exit 4)
              } | while IFS= read -r v; do echo "pipe:$v"; done
              echo "pipe:$?"
              return 3
            }
            inner a "$x" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait
    echo "wait:$?"
  )
  trap - RETURN
else
  echo "no:$x"
fi
