inner() { echo saw-$shade; shade=teal; }
outer() { local shade=red; kill -USR2 $$; echo local-$shade; }
shade=grey
trap inner USR2
trap outer USR1
kill -USR1 $$
echo global-$shade
