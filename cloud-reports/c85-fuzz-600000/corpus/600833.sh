x=a
if [[ -n $x ]]; then
  (
    (
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            case "$x$1" in
              [ab]*)
                i=0
                while (( i < 2 )); do
                  (( ++i ))
                  x+=z
                  printf '<%s>\n' "32:$x:$1:$#"
                  :
                  if (( i == 2 )); then break; fi
                  echo "iter:$?:$i"
                done
              ;;&
              b*|*a) echo "also:$?:$x" ;;
              *) echo "other:$x" ;;
            esac
            return 0
          }
          ! inner "$x" next
          echo "fn:$?:$x"
        }
        outer a b
      } &>out <<<"in-$x"
      echo "fd:$?"
      cat out
      exit 3
    ) &
    wait
    echo "wait:$?"
  )
else
  echo "no:$x"
fi
