x=ax
if (( $# == 0 )); then
  v=$(
    (
      set -m
      (
        set -E
        trap 'echo "ERR:$?:$x"' ERR
        x+=z
        printf '%s ' "94:$x:$1:$#"
        :
        trap - ERR
      ) &
      wait -f %+
      echo "wait:$?"
    )
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
