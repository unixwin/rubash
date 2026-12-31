x=by
for i in 1 2 3; do
  if (( i > 1 )); then continue; fi
  outer() {
    local x=$1
    inner() {
      local x=$1
      (
        (
          if [[ $x = a* ]]; then
            case "$x$i" in
              a*)
                trap 'echo "DEBUG:$?:$x"' DEBUG
                x+=z
                printf '%s\0' "43:$?:$x"
                (( n % 2 ))
                trap - DEBUG
              ;;
              b*|*a) echo "also:$?:$x" ;&
              *) echo "other:$x" ;;
            esac
          else
            echo "no:$x"
          fi
          exit 3
        ) &
        wait -f "$!"
        echo "wait:$?"
      )
      return 0
    }
    inner "$x" next
    echo "fn:$?:$x"
  }
  outer a b
  :
done
echo "end:$?:$x"
