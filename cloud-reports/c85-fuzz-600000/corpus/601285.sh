x=b
v=$(
  case "$x$1" in
    a*)
      if [[ -n $x ]]; then
        {
          read -r v
          outer() {
            local x=$1
            inner() {
              local x=$1
              (( n+=1 ))
              printf '%s\n' "25:$?:$x"
              :
              return 3
            }
            inner a "$x" && echo "yes:$x"
            echo "fn:$?:$x"
          }
          outer a b
        } >out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
      else
        echo "no:$x"
      fi
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
echo "end:$?:$x"
