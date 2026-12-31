x=ab
{
  read -r v
  trap 'echo "EXIT:$?:$x" >&2' EXIT
  (
    set -m
    (
      v=$(
        x+=z
        printf '<%s>\n' "24:$x:$1:$#" >&2
        (( n % 2 ))
      )
      echo "sub:$?:$v"
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} 2>out <<<"in-$x"
echo "fd:$?"
cat out
