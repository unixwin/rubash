x=ab
{
  outer() {
    local x=$1
    inner() {
      local x=$1
      for i in 1 2 3; do
        for j in a b; do
          case "$x$1" in
            a*)
              (
                (
                  (( n+=1 ))
                  printf '%s\n' "25:$x:$i:$j"
                  (( n % 2 ))
                  exit 0
                ) &
                wait -f "$!"
                echo "wait:$?"
              )
            ;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
          if (( i == 2 )); then break 2; fi
          echo "iter:$?:$i"
        done
      done
    }
    inner "$@" && echo "yes:$x"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} 2>&1 >out
echo "fd:$?"
cat out
echo "end:$?:$x"
