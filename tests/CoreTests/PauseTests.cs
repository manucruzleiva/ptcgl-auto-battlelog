using System;
using System.IO;
using PtcglAutoBattleLog.Core;

// "Pause saving" in the client: while paused, a match that ends is not saved, not even after a resume.
static partial class Program
{
    static void PausedSaving()
    {
        Console.WriteLine("\n64. paused: the match that ends is not saved, then saving resumes");
        var dir = TempDir();
        var store = new LogStore(dir);
        var api = new ReflectionGameApi(_ => { }, null) { Assemblies = () => new[] { typeof(Program).Assembly } };
        bool paused = true;
        var watcher = new MatchWatcher(api, store, _ => { }) { Paused = () => paused };
        var t = new DateTime(2026, 12, 2, 18, 0, 0, DateTimeKind.Utc);
        StartMatch("p-1", true, "Gary");
        Log("Setup");
        watcher.Tick(t);
        GameOver(1);
        Log("Ash wins.");
        for (int i = 1; i <= 10; i++) watcher.Tick(t.AddSeconds(i));
        paused = false;
        for (int i = 11; i <= 20; i++) watcher.Tick(t.AddSeconds(i));
        Check(watcher.SavedCount == 0 && (!Directory.Exists(dir) || Directory.GetFiles(dir, "*.txt").Length == 0), "the match that ended while paused stays unsaved after the resume");

        StartMatch("p-2", true, "Brock");
        Log("Setup 2");
        watcher.Tick(t.AddSeconds(30));
        GameOver(1);
        Log("Ash wins again.");
        for (int i = 31; i <= 50; i++) watcher.Tick(t.AddSeconds(i));
        Check(watcher.SavedCount == 1 && watcher.LastSavedPath != null && watcher.LastSavedPath.Contains("Brock"), "the next match is saved");
        api.Unhook();
        NetworkMatchController.currentMatchInfo = null;
        try { Directory.Delete(dir, true); } catch { }
    }
}
