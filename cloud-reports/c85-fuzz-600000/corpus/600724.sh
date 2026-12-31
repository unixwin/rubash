x=by
set -T
trap 'echo "RETURN:$?:$x"' RETURN
if (( $# == 0 )); then
  (
    (
      v=$(
        (( n+=1 ))
        printf '%s ' "91:$x" >&2
        :
      )
      echo "sub:$?:$v"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
else
  echo "no:$x"
fi
trap - RETURN
echo "end:$?:$x"
