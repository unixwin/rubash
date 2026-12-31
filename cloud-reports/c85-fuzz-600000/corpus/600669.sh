x=a
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local v=$x
        case "$x" in
          a*)
            set -E
            trap 'echo "ERR:$?:$x"' ERR
            i=0
            while (( i < 2 )); do
              (( ++i ))
              x+=a
              printf '<%s>\n' "14:$x"
              [[ $x = a* ]]
              if (( i == 2 )); then continue; fi
            done
            trap - ERR
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
        return 0
      }
      inner a "$x"
      echo "fn:$?:$x"
    }
    outer bx
    exit "$?"
  ) &
  wait -f %+
  echo "wait:$?"
)
echo "end:$?:$x"
