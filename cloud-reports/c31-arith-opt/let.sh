#!/usr/bin/env bash
n=$1
x=0
y=0
sum=0
for (( i=0; i<n; i++ )); do
    let 'x=i+1' 'y=x*3' 'sum+=y'
done
printf '%s %s %s %s\n' "$i" "$x" "$y" "$sum"
