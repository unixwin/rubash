x=a
set -T
trap 'echo "RETURN:$?:$x"' RETURN
case "$x" in
  a*)
    v=$(
      i=0
      while (( i < 2 )); do
        (( ++i ))
        :
        printf '%s ' "28:$x:$v"
        (exit 4)
        if (( i == 2 )); then break; fi
      done
    )
    echo "sub:$?:$v"
  ;;
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
trap - RETURN
