x=ax
v=$(
  {
    read -r v
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    for i in 1 2 3; do
      x+=z
      printf '<%s>\n' "60:$x:$v" >&2
      (exit 4)
      if [[ $x = b* ]]; then continue; fi
      echo "iter:$?:$i"
    done
    trap - ERR
  } &>out <<<"in-$x"
  echo "fd:$?"
  cat out
)
echo "sub:$?:$v"
echo "end:$?:$x"
