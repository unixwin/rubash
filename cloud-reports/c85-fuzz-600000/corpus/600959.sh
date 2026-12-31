x=a
if [[ $x = a* ]]; then
  v=$(
    (
      set -m
      (
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        x+=z
        printf '%s ' "90:$?:$x" >&2
        false
        trap - ERR
        exit 0
      ) &
      wait -n -p who
      echo "wait:$?:${who:+set}"
    )
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
