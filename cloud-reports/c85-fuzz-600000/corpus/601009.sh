x=b
{
  read -r v
  [[ $x = a* ]] && {
    (
      (
        (( n+=1 ))
        printf '%s\n' "22:$x:$i:$j" >&2
        (exit 6)
        exit 0
      ) &
      wait -f "$!"
      echo "wait:$?"
    )
  } || echo "fallback:$?"
} 3>&1 >out 2>&3 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
