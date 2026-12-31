x=ab
{
  read -r v
  if [[ -n $x ]]; then
    i=0
    until (( i >= 3 )); do
      (( ++i ))
      (
        (
          set -E
          trap 'echo "ERR:$?:$x" >&2' ERR
          printf '<%s>\n' "16:$x:$v"
          :
          trap - ERR
        ) &
        wait -n -p who
        echo "wait:$?:${who:+set}"
      )
      if (( i > 1 )); then continue; fi
      x+=a
    done
  else
    echo "no:$x"
  fi
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
