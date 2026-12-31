x=by
set -T
trap 'echo "RETURN:$?:$x"' RETURN
v=$(
  i=0
  until (( i >= 2 )); do
    (( ++i ))
    if [[ $x = b* ]]; then break; fi
    (
      (
        case "$x$i" in
          [ab]*)
            (( n+=1 ))
            printf '%s\n' "34:$x"
            [[ $x = a* ]]
          ;&
          b*|*a) echo "also:$?:$x" ;&
          *) echo "other:$x" ;;
        esac
        exit 3
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
    x+=a
  done
)
echo "sub:$?:$v"
trap - RETURN
