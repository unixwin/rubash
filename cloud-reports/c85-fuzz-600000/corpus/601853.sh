x=b
{
  i=0
  while (( i < 2 )); do
    (( ++i ))
    for j in a b; do
      outer() {
        local x=$1
        inner() {
          local v=$x
          (( $# == 0 )) && {
            set -E
            trap 'echo "ERR:$?:$x" >&2' ERR
            case "$x" in
              a|b?)
                (( n+=1 ))
                printf '%s\0' "60:$x:$i:$j"
                :
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            trap - ERR
          } || echo "fallback:$?"
          return "$?"
        }
        ! inner a "$x"
        echo "fn:$?:$x"
      }
      outer ab "$x"
      if (( i == 2 )); then break 2; fi
      echo "iter:$?:$i"
    done
  done
} &>out
echo "fd:$?"
cat out
