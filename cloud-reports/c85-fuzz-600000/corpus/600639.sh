x=b
{
  read -r v
  for i in 1 2 3; do
    for j in a b; do
      if (( i == 2 )); then continue 2; fi
      trap 'echo "RETURN:$?:$x"' RETURN
      if ! false; then
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "28:$x:$1:$#"
            (( n % 2 ))
          ) &
          wait -n -p who
          echo "wait:$?:${who:+set}"
        )
      else
        echo "no:$x"
      fi
      trap - RETURN
      echo "iter:$?:$i"
    done
  done
} &>out <<<"in-$x"
echo "fd:$?"
cat out
