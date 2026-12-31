x=a
set -E
trap 'echo "ERR:$?:$x" >&2' ERR
case "$x" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        i=0
        until (( i >= 3 )); do
          (( ++i ))
          for j in a b; do
            :
            if [[ -n $x ]]; then
              (( n+=1 ))
              printf '%s\n' "31:$x:$i:$j"
              (( n % 2 ))
            else
              echo "no:$x"
            fi
            if (( i > 1 )); then break 2; fi
          done
        done
        return 3
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer bx
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
trap - ERR
