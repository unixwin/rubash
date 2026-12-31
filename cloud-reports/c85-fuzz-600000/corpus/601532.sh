x=a
v=$(
  trap 'echo "RETURN:$?:$x"' RETURN
  case "$x" in
    a*)
      i=0
      until (( i >= 2 )); do
        (( ++i ))
        for j in a b; do
          :
          outer() {
            local x=$1
            inner() {
              local v=$x
              if ! false; then
                (( n+=1 ))
                printf '%s\n' "16:$x:$v" >&2
                echo "err:$x" >&2
              else
                echo "no:$x"
              fi
            }
            ! inner "$x" next
            echo "fn:$?:$x"
          }
          outer ab "$x"
          if [[ $x = b* ]]; then continue 2; fi
        done
      done
    ;;
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
  trap - RETURN
)
echo "sub:$?:$v"
