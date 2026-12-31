x=ab
v=$(
  (
    set -m
    (
      case "$x$i" in
        a*|b*)
          outer() {
            local x=$1
            inner() {
              local x=$1
              trap 'echo "EXIT:$?:$x"' EXIT
              (( n+=1 ))
              printf '<%s>\n' "53:$?:$x"
              (( n % 2 ))
              return "$?"
            }
            ! inner "$x" next
            echo "fn:$?:$x"
          }
          outer ab "$x"
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait -f %+
    echo "wait:$?"
  )
)
echo "sub:$?:$v"
