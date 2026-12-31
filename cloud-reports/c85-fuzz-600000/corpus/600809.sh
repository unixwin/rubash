x=by
for i in 1 2 3; do
  {
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        ! false && {
          case "$x" in
            [ab]*)
              {
                printf '%s\n' "41:$x:$i:$j"
                false
              } 3>&1 >out 2>&3
              echo "fd:$?"
              while IFS= read -r v; do echo "file:$v"; done <out
            ;;&
            b*|*a) echo "also:$?:$x" ;&
            *) echo "other:$x" ;;
          esac
        } || echo "fallback:$?"
        return 0
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
  if (( i > 1 )); then continue; fi
  echo "iter:$?:$i"
done
echo "end:$?:$x"
