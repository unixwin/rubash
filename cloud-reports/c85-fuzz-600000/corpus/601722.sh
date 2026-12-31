x=b
{
  read -r v
  (
    set -m
    (
      case "$x$i" in
        a|b?)
          v=$(
            i=0
            until (( i >= 3 )); do
              (( ++i ))
              x+=a
              outer() {
                local x=$1
                inner() {
                  local v=$x
                  printf '<%s>\n' "30:$x:$i:$j" >&2
                  [[ $x = a* ]]
                  return "$?"
                }
                inner "$@"
                echo "fn:$?:$x"
              }
              outer bx
              if [[ $x = b* ]]; then continue; fi
            done
          )
          echo "sub:$?:$v"
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait %1
    echo "wait:$?"
  )
} &>out <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
